use super::pick;

fn devices(names: &[&str]) -> Vec<(u32, String)> {
    names
        .iter()
        .zip(1..)
        .map(|(n, id)| (id, (*n).to_owned()))
        .collect()
}

// req: ENG-AUD-032
#[test]
fn a_pinned_device_is_played_on_while_present_and_the_default_while_gone() {
    let pinned = Some("USB Headset");
    let plugged = devices(&["Speakers", "USB Headset"]);
    assert_eq!(pick(pinned, &plugged), Some(1));
    let unplugged = devices(&["Speakers"]);
    assert_eq!(pick(pinned, &unplugged), None, "falls back to the default");
    let replugged = devices(&["Speakers", "HDMI", "USB Headset"]);
    assert_eq!(
        pick(pinned, &replugged),
        Some(2),
        "moves back when it returns"
    );
}

// req: ENG-AUD-031
#[test]
fn an_unpinned_output_plays_on_the_default_device() {
    assert_eq!(pick(None, &devices(&["Speakers", "USB Headset"])), None);
}
