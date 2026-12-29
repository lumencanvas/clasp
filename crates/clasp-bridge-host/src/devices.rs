//! The devices a bridge on this host could use: serial ports for DMX and
//! MIDI ports, as the bridges themselves will see them. Empty for a build
//! without those bridges.

use serde::Serialize;

/// A serial port, USB ones with what the device says it is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct SerialPort {
    pub path: String,
    /// Product, maker and ids, for a USB port.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub usb: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Devices {
    /// USB ports first.
    pub serial_ports: Vec<SerialPort>,
    pub midi_inputs: Vec<String>,
    pub midi_outputs: Vec<String>,
}

/// List them now. Takes a moment on some systems: call it off the hot path.
pub fn devices() -> Devices {
    #[allow(unused_mut)]
    let mut found = Devices::default();
    #[cfg(feature = "dmx")]
    {
        found.serial_ports = clasp_bridge::DmxBridge::describe_ports()
            .unwrap_or_default()
            .into_iter()
            .map(|p| SerialPort {
                path: p.path,
                usb: p.usb,
            })
            .collect();
    }
    #[cfg(feature = "midi")]
    {
        found.midi_inputs = clasp_bridge::MidiBridge::list_input_ports().unwrap_or_default();
        found.midi_outputs = clasp_bridge::MidiBridge::list_output_ports().unwrap_or_default();
    }
    found
}
