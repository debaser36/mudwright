use mudwright_core::{ContentLocation, Position};

fn main() {
    let _ = ContentLocation::new("items.ron", Position::KeyPath("sword".into()), "sword");
}
