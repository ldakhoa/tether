use super::*;

#[test]
fn tells_a_removed_mac_it_can_stop_and_needs_a_new_token_in_one_close_frame() {
    for reason in [MAC_REMOVED, MAC_TOKEN_EXPIRED, MAC_TOKEN_REFUSED] {
        assert!(reason.len() <= 123, "{} bytes: {reason}", reason.len());
        assert!(reason.contains("You can stop"), "{reason}");
        assert!(reason.contains("needs a new token"), "{reason}");
    }
}
