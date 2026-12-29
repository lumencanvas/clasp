//! Reading properties: many to a request where the device takes it, one
//! to a request where it does not.

use std::collections::HashMap;

use bacnet_encoding::primitives::decode_application_value;
use bacnet_types::constructed::ReadAccessSpecification;
use bacnet_types::enums::PropertyIdentifier;
use bacnet_types::error::{Error, RemoteError};
use bacnet_types::primitives::{ObjectIdentifier, PropertyValue};

use super::{is_link, no_rpm, said, Client};

/// What the device answered, by object, property and element.
#[derive(Default)]
pub(super) struct Answers(
    HashMap<(ObjectIdentifier, PropertyIdentifier, Option<u32>), Result<PropertyValue, String>>,
);

impl Answers {
    pub(super) fn get(
        &self,
        object: ObjectIdentifier,
        property: PropertyIdentifier,
        index: Option<u32>,
    ) -> Option<&Result<PropertyValue, String>> {
        self.0.get(&(object, property, index))
    }
}

/// Read `specs` from the device at `to` with one ReadPropertyMultiple,
/// or a property at a time when `rpm` is false or the device turns it
/// down (and then `rpm` becomes false when the device does not take it at
/// all). A refusal is an answer; only a device that stops answering is
/// an `Err`.
pub(super) async fn read(
    client: &Client,
    to: &[u8; 6],
    rpm: &mut bool,
    specs: Vec<ReadAccessSpecification>,
    addr: &str,
) -> Result<Answers, Error> {
    let mut answers = Answers::default();
    if *rpm {
        match client.read_property_multiple(to, specs.clone()).await {
            Ok(ack) => {
                for object in ack.list_of_read_access_results {
                    for r in object.list_of_results {
                        let answer = match (r.property_value, r.error) {
                            (Some(bytes), _) => decode(&bytes),
                            (None, Some((class, code))) => {
                                Err(said(&Error::Remote(RemoteError::Error { class, code })))
                            }
                            (None, None) => Err("no answer".into()),
                        };
                        answers.0.insert(
                            (
                                object.object_identifier,
                                r.property_identifier,
                                r.property_array_index,
                            ),
                            answer,
                        );
                    }
                }
                return Ok(answers);
            }
            Err(e) if is_link(&e) => return Err(e),
            Err(e) if no_rpm(&e) => {
                tracing::info!(
                    "bacnet {addr}: no ReadPropertyMultiple ({}): one property a request",
                    said(&e)
                );
                *rpm = false;
            }
            // One bad object fails the whole request on some devices: ask
            // a property at a time to find it.
            Err(_) => {}
        }
    }
    for spec in specs {
        for r in spec.list_of_property_references {
            let key = (
                spec.object_identifier,
                r.property_identifier,
                r.property_array_index,
            );
            let answer = match client.read_property(to, key.0, key.1, key.2).await {
                Ok(ack) => decode(&ack.property_value),
                Err(e) if is_link(&e) => return Err(e),
                Err(e) => Err(said(&e)),
            };
            answers.0.insert(key, answer);
        }
    }
    Ok(answers)
}

/// A property's value from its application-tagged bytes: one value, or
/// the list of them an array or list holds.
pub(super) fn decode(bytes: &[u8]) -> Result<PropertyValue, String> {
    let mut values = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let (value, next) = decode_application_value(bytes, at)
            .map_err(|e| format!("cannot read the value: {e}"))?;
        if next <= at {
            break;
        }
        values.push(value);
        at = next;
    }
    match values.len() {
        0 => Ok(PropertyValue::List(Vec::new())),
        1 => Ok(values.remove(0)),
        _ => Ok(PropertyValue::List(values)),
    }
}
