//! Writing a point: a control operated as its `ctlModel` says, a setting
//! of a setting group by the edit sequence, or any other setting as it is.

use iec61850_kit::client::ControlModel;
use iec61850_kit::common::Fc;
use iec61850_kit::proto::data::Value as Mms;
use iec61850_kit::Error;

use super::link::Link;
use super::settings::Settings;
use super::source::Source;
use crate::driver::DriverError;

/// What the kit's client says when an operation under enhanced security
/// is not ended in time (iec61850-kit 0.9, client/control.rs).
const NO_TERMINATION: &str = "no command termination arrived";

/// Operate the control `source` with `value`.
pub(super) async fn operate(
    link: &Link,
    settings: &Settings,
    source: Source,
    model: ControlModel,
    value: Mms,
) -> Result<(), DriverError> {
    if model == ControlModel::StatusOnly {
        return Err(DriverError::Device(format!(
            "{} is status only: its ctlModel takes no control",
            source.shown()
        )));
    }
    let (originator, origin, check, wait) = (
        settings.originator.clone(),
        settings.origin,
        settings.check,
        settings.operate_timeout,
    );
    link.call(move |c| {
        let done = c
            .control(&source.reference())
            .model(model)
            .origin(origin, &originator)
            .check(check)
            .timeout(wait)
            .execute(&value);
        match done {
            Ok(_) => Ok(Ok(())),
            // The IED took the operation and has not said it ended: the
            // association is fine, and a switch may still be moving.
            Err(Error::Io(why)) if why == NO_TERMINATION => Ok(Err(format!(
                "the IED took the operation but did not say it ended within {} s \
                 (operate_timeout_ms); it may still be under way",
                wait.as_secs()
            ))),
            Err(e) => Err(e),
        }
    })
    .await?
    .map_err(DriverError::Device)
}

/// Write the setting `source` with `value`. A setting of a setting group
/// (`SG`, or its edit copy `SE`) goes into the group `setting_group`
/// names, or the one in force: select it for editing, write, confirm.
pub(super) async fn set(
    link: &Link,
    settings: &Settings,
    source: Source,
    value: Mms,
) -> Result<(), DriverError> {
    if !matches!(source.fc, Fc::SG | Fc::SE) {
        return link
            .call(move |c| c.write(&source.mms(), source.fc, &value))
            .await;
    }
    let chosen = settings.setting_group;
    link.call(move |c| {
        let block = format!("{}/LLN0", source.ld);
        let group = match chosen {
            Some(group) => group,
            None => c
                .read_sgcb(&block)?
                .act_sg
                .ok_or(Error::NotFound("the setting group in force"))?,
        };
        c.edit_setting_group(&block, group, &[(source.reference().as_str(), value)])
    })
    .await
}
