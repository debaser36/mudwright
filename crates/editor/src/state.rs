//! The editor's state of one user, kept in a file in the user data directory and never in a
//! content root (ENG-EDIT, Opening the editor).

use std::io;
use std::path::Path;

use mudwright_core::math::Vec3;

use crate::sources::write_atomic;

/// Where the user's last editor session was.
#[derive(Debug, Clone, PartialEq)]
pub struct EditorState {
    /// The region the editor showed.
    pub region: String,
    /// The editor camera's position.
    pub camera: Vec3,
    /// The editor's music toggle: whether music plays in Edit (ENG-AUD-048). Off unless the
    /// file says on.
    pub music: bool,
}

impl EditorState {
    /// The state in the file at `path`, `None` if there is none; a file that can't be read
    /// or parsed is warned about and counts as none.
    pub fn load(path: &Path) -> Option<Self> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
            Err(e) => {
                log::warn!("can't read the editor state {}: {e}", path.display());
                return None;
            }
        };
        let state = Self::parse(&text);
        if state.is_none() {
            log::warn!("the editor state {} isn't valid; ignored", path.display());
        }
        state
    }

    fn parse(text: &str) -> Option<Self> {
        let table: toml::Table = text.parse().ok()?;
        let region = table.get("region")?.as_str()?.to_owned();
        let camera = table.get("camera")?.as_array()?;
        let [x, y, z] = camera.as_slice() else {
            return None;
        };
        let axis = |v: &toml::Value| v.as_float().filter(|f| f.is_finite()).map(|f| f as f32);
        Some(Self {
            region,
            camera: Vec3::new(axis(x)?, axis(y)?, axis(z)?),
            music: table
                .get("music")
                .and_then(toml::Value::as_bool)
                .unwrap_or(false),
        })
    }

    /// Writes the state to the file at `path`, replacing it whole.
    pub fn store(&self, path: &Path) -> io::Result<()> {
        let mut table = toml::Table::new();
        table.insert("region".to_owned(), self.region.clone().into());
        let camera = self.camera.to_array().map(f64::from);
        table.insert("camera".to_owned(), camera.to_vec().into());
        table.insert("music".to_owned(), self.music.into());
        write_atomic(path, Some(table.to_string().as_bytes()))
    }
}
