//! Looking through a controller for points: its tags and programs, the
//! members of its structures, the elements of its arrays.

use std::collections::HashMap;

use enip::{Client, Error, SymbolType, TagPath, Template};

use super::{value, Settings};
use crate::browse::{Browsed, Found, MOST_FOUND};
use crate::datatype::Kind;
use crate::driver::Reading;

/// Entries of the tag list that hold no data: a program's map, a task, a
/// connection, a routine.
const NOT_DATA: &[&str] = &["Map:", "Task:", "Cxn:", "Routine:"];

/// Look through the controller `settings` reach, at `at`: its tags and
/// programs when `None`, a program's tags at `Program:Name`, a
/// structure's members or an array's elements at a tag's name.
pub async fn browse(settings: &Settings, at: Option<&str>) -> Result<Browsed, String> {
    let mut client = Client::connect(settings.addr.as_str(), settings.options.clone())
        .await
        .map_err(|e| e.to_string())?;
    let at = at.map(str::trim).filter(|s| !s.is_empty());
    let result = {
        let mut look = Look {
            client: &mut client,
            templates: HashMap::new(),
        };
        look.at(at).await
    };
    let result = match result {
        Ok((mut found, more)) => {
            values(&mut client, &mut found).await;
            Ok((found, more))
        }
        Err(e) => Err(e.to_string()),
    };
    client.close().await;
    let (found, more) = result?;
    Ok(Browsed {
        at: at.unwrap_or_default().to_string(),
        found,
        more,
    })
}

struct Look<'a> {
    client: &'a mut Client,
    templates: HashMap<u16, Template>,
}

impl Look<'_> {
    async fn at(&mut self, at: Option<&str>) -> Result<(Vec<Found>, bool), Error> {
        let mut found = Vec::new();
        match at {
            None => {
                for symbol in self.client.tags().await? {
                    if NOT_DATA.iter().any(|p| symbol.name.starts_with(p)) {
                        continue;
                    }
                    if symbol.program().is_some() {
                        found.push(folder(&symbol.name));
                    } else {
                        found.push(self.found(&symbol.name, symbol.ty, &symbol.dims).await?);
                    }
                }
            }
            Some(at) if at.starts_with("Program:") && !at.contains('.') => {
                for symbol in self.client.program_tags(at).await? {
                    found.push(self.found(&symbol.name, symbol.ty, &symbol.dims).await?);
                }
            }
            Some(at) => found = self.inside(at).await?,
        }
        let more = found.len() > MOST_FOUND;
        found.truncate(MOST_FOUND);
        Ok((found, more))
    }

    async fn template(&mut self, id: u16) -> Result<&Template, Error> {
        if !self.templates.contains_key(&id) {
            let template = self.client.template(id).await?;
            self.templates.insert(id, template);
        }
        Ok(&self.templates[&id])
    }

    /// What `source`, of type `ty` and array dimensions `dims`, is: an
    /// array or a structure to open, or a value.
    async fn found(&mut self, source: &str, ty: SymbolType, dims: &[u32]) -> Result<Found, Error> {
        let name = source
            .strip_prefix("Program:")
            .unwrap_or(source)
            .to_string();
        let (type_name, string) = match (ty.atomic(), ty.template()) {
            (Some(atomic), _) => (atomic.name().to_string(), false),
            (_, Some(id)) => {
                let template = self.template(id).await?;
                (template.name.clone(), template.string_capacity().is_some())
            }
            _ => ("unknown".to_string(), false),
        };
        let array = !dims.is_empty();
        let opens = array || (ty.is_struct() && !string);
        let data_type = if array {
            let dims: Vec<String> = dims.iter().map(u32::to_string).collect();
            format!("{type_name}[{}]", dims.join(","))
        } else {
            type_name
        };
        Ok(Found {
            source: source.to_string(),
            name,
            label: None,
            class: if opens { "object" } else { "variable" },
            opens,
            data_type: Some(data_type),
            // A string type of the program's own reads as text only when
            // its point says so.
            kind: (string && !array).then_some("string"),
            readable: true,
            writable: true,
            value: None,
            unit: None,
            range: None,
            description: None,
        })
    }

    /// The members of the structure at `at`, or the elements of the
    /// array.
    async fn inside(&mut self, at: &str) -> Result<Vec<Found>, Error> {
        let path = TagPath::parse(at)?;
        if path.bit().is_some() {
            return Ok(Vec::new());
        }
        let (scope, rest) = match at.split_once('.') {
            Some((scope, rest)) if scope.starts_with("Program:") => (Some(scope), rest),
            _ => (None, at),
        };
        let mut parts = rest.split('.');
        let (base, indexed) = split_index(parts.next().unwrap_or_default());
        let symbols = match scope {
            Some(program) => self.client.program_tags(program).await?,
            None => self.client.tags().await?,
        };
        let full = scope.map_or_else(|| base.to_string(), |p| format!("{p}.{base}"));
        let symbol = symbols
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case(&full))
            .ok_or_else(|| Error::Invalid(format!("the controller has no tag {full}")))?;
        let mut ty = symbol.ty;
        let mut dims = if indexed {
            Vec::new()
        } else {
            symbol.dims.clone()
        };
        for part in parts {
            let (name, indexed) = split_index(part);
            let id = ty
                .template()
                .ok_or_else(|| Error::Invalid(format!("{at}: {name} is not in a structure")))?;
            let member = self
                .template(id)
                .await?
                .members
                .iter()
                .find(|m| !m.hidden() && m.name.eq_ignore_ascii_case(name))
                .cloned()
                .ok_or_else(|| Error::Invalid(format!("{at}: no member {name}")))?;
            ty = member.ty;
            dims = match member.array_len() {
                Some(n) if !indexed => vec![u32::from(n)],
                _ => Vec::new(),
            };
        }
        if !dims.is_empty() {
            return self.elements(at, ty, &dims).await;
        }
        let Some(id) = ty.template() else {
            return Ok(Vec::new());
        };
        let members = self.template(id).await?.members.clone();
        let mut found = Vec::new();
        for member in members.iter().filter(|m| !m.hidden()) {
            let source = format!("{at}.{}", member.name);
            let dims: Vec<u32> = member.array_len().map(u32::from).into_iter().collect();
            found.push(self.found(&source, member.ty, &dims).await?);
        }
        Ok(found)
    }

    /// The elements of the array at `at`, up to one more than are shown.
    async fn elements(
        &mut self,
        at: &str,
        ty: SymbolType,
        dims: &[u32],
    ) -> Result<Vec<Found>, Error> {
        let total: usize = dims.iter().map(|d| *d as usize).product();
        let mut found = Vec::new();
        for flat in 0..total.min(MOST_FOUND + 1) {
            let mut rest = flat;
            let mut index = vec![0; dims.len()];
            for (slot, d) in index.iter_mut().zip(dims).rev() {
                *slot = rest % *d as usize;
                rest /= *d as usize;
            }
            let index: Vec<String> = index.iter().map(usize::to_string).collect();
            let source = format!("{at}[{}]", index.join(","));
            found.push(self.found(&source, ty, &[]).await?);
        }
        Ok(found)
    }
}

/// A part of a tag's name, and whether it has an index.
fn split_index(part: &str) -> (&str, bool) {
    match part.split_once('[') {
        Some((name, _)) => (name, true),
        None => (part, false),
    }
}

fn folder(name: &str) -> Found {
    Found {
        source: name.to_string(),
        name: name.strip_prefix("Program:").unwrap_or(name).to_string(),
        label: Some(name.to_string()),
        class: "folder",
        opens: true,
        data_type: None,
        kind: None,
        readable: false,
        writable: false,
        value: None,
        unit: None,
        range: None,
        description: None,
    }
}

/// Read the values of the variables found, in batches; one that cannot
/// be read is left without.
async fn values(client: &mut Client, found: &mut [Found]) {
    let at: Vec<usize> = (0..found.len())
        .filter(|&i| found[i].class == "variable")
        .collect();
    let paths: Vec<TagPath> = at
        .iter()
        .filter_map(|&i| TagPath::parse(&found[i].source).ok())
        .collect();
    if paths.len() != at.len() {
        return;
    }
    let Ok(values) = client.read_many(&paths).await else {
        return;
    };
    for (&i, value) in at.iter().zip(values) {
        // A structure shown as a value is a string: one of the program's
        // own string types, read as text too.
        let Ok(value) = value else { continue };
        let text = matches!(value, enip::Value::Struct { .. }).then_some(Kind::String(0));
        if let Reading::Good(value) = value::reading(&value, text) {
            found[i].value = Some(value);
        }
    }
}
