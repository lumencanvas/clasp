//! The MIDI ports this computer has, as the MIDI bridge will see them, for
//! the app's port pickers. The system's own MIDI list does this on every
//! platform; reports from elsewhere (system_profiler, aconnect) left ports
//! out or named them differently.

/// `{"inputs": [...], "outputs": [...]}`, each a port name; empty lists
/// when this service was built without MIDI.
pub fn list() -> serde_json::Value {
    #[cfg(feature = "midi")]
    {
        use clasp_bridge::MidiBridge;
        let inputs = MidiBridge::list_input_ports().unwrap_or_default();
        let outputs = MidiBridge::list_output_ports().unwrap_or_default();
        serde_json::json!({ "inputs": inputs, "outputs": outputs })
    }
    #[cfg(not(feature = "midi"))]
    {
        serde_json::json!({ "inputs": [], "outputs": [] })
    }
}
