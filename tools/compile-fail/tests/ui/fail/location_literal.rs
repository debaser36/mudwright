use mudwright_core::{ContentLocation, Position};

fn main() {
    let _ = ContentLocation {
        file: "items.ron".into(),
        position: Position::KeyPath("sword".into()),
        mod_id: None,
    };
}
