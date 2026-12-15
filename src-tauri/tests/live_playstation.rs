use velocity_desktop_lib::core::playstation;

#[test]
fn local_playstation_search_returns_only_ps5_replies() {
    let found = playstation::search_network().expect("search");
    for sighting in found {
        assert_eq!(sighting.host_type.as_deref(), Some("PS5"));
        assert!(!sighting.address.is_unspecified());
        assert!(
            sighting
                .host_id
                .as_ref()
                .is_none_or(|value| value.len() == 12)
        );
    }
}
