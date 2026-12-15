// Shared by the recording client and the Core test transport. Call on self CREATE only.
pub fn active_mover(guid: u64) -> (u16, [u8; 8]) {
    assert_ne!(guid, 0, "an active player must have a GUID");
    (0x026a, guid.to_le_bytes())
}
