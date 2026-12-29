//! the presets window's side of the core: the bundled ones, and a folder of
//! the person's own next to the app's settings

use std::path::PathBuf;
use std::sync::OnceLock;

use preflight_core::preset::{self, Ask, Form, Kind, Library, Preset, Screen};
use preflight_core::sheet::{self, Matches, Reading};
use preflight_core::tools::without_appimage;
use preflight_core::vocab::{FIELDS, Field, FieldInfo};
use serde::Serialize;

use super::{CmdResult, blocking};

static LIBRARY: OnceLock<Library> = OnceLock::new();

/// a preset is a page of text. anything bigger was picked by mistake
const FILE_LIMIT: u64 = 256 * 1024;

pub fn open_library(dir: PathBuf) {
    let _ = LIBRARY.set(Library::new(dir));
}

fn library() -> Result<&'static Library, String> {
    LIBRARY
        .get()
        .ok_or_else(|| "the presets folder isn't open yet".into())
}

pub fn load(id: &str) -> CmdResult<Preset> {
    match LIBRARY.get() {
        Some(l) => Ok(l.load(id)?),
        None => Ok(preset::load(id)?),
    }
}

#[derive(Serialize)]
pub struct Shown {
    id: String,
    name: String,
    summary: Option<String>,
    kind: Kind,
    source: Option<String>,
    read_on: Option<String>,
    edition: Option<String>,
    covers: Option<String>,
    screen: Option<Screen>,
    notes: Option<String>,
    reminders: Vec<String>,
    asks: Vec<Ask>,
}

impl From<Preset> for Shown {
    fn from(p: Preset) -> Self {
        Self {
            asks: preset::asks(&p),
            id: p.id,
            name: p.name,
            summary: p.summary,
            kind: p.kind,
            source: p.source,
            read_on: p.read_on,
            edition: p.edition,
            covers: p.covers,
            screen: p.screen,
            notes: p.notes,
            reminders: p.reminders,
        }
    }
}

#[tauri::command]
pub async fn presets() -> CmdResult<Vec<Shown>> {
    blocking(|| {
        let own = LIBRARY.get().map(Library::list).unwrap_or_default();
        Ok(own
            .into_iter()
            .chain(preset::bundled())
            .map(Shown::from)
            .collect())
    })
    .await
}

#[tauri::command]
pub fn vocabulary() -> &'static [FieldInfo] {
    FIELDS
}

#[tauri::command]
pub async fn preset_form(id: String) -> CmdResult<Form> {
    blocking(move || Ok(Form::of(&load(&id)?))).await
}

/// gives back the id, which a new preset gets here
#[tauri::command]
pub async fn save_preset(form: Form, id: Option<String>) -> CmdResult<String> {
    blocking(move || Ok(library()?.save(&form, id.as_deref())?.id)).await
}

#[tauri::command]
pub async fn delete_preset(id: String) -> CmdResult<()> {
    blocking(move || Ok(library()?.delete(&id)?)).await
}

#[tauri::command]
pub async fn export_preset(id: String, path: PathBuf) -> CmdResult<()> {
    blocking(move || Ok(library()?.export(&id, &path)?)).await
}

#[tauri::command]
pub async fn import_preset(path: PathBuf) -> CmdResult<String> {
    blocking(move || {
        let size = std::fs::metadata(&path).map_err(preflight_core::Error::from)?;
        if size.len() > FILE_LIMIT {
            return Err(String::from("that file is too big to be a preset").into());
        }
        Ok(library()?.import(&path)?.id)
    })
    .await
}

#[tauri::command]
pub async fn read_sheet(text: String) -> CmdResult<Reading> {
    blocking(move || Ok(sheet::read(&text))).await
}

#[tauri::command]
pub fn match_choice(field: Field, text: String) -> Matches {
    sheet::match_field(field, &text)
}

/// a shared preset can name any page, so only a web address is opened
#[tauri::command]
pub async fn open_source(id: String) -> CmdResult<()> {
    blocking(move || {
        let source = load(&id)?.source.unwrap_or_default();
        if !(source.starts_with("https://") || source.starts_with("http://")) {
            return Err(String::from("this preset has no web page").into());
        }
        for mut cmd in open::commands(source) {
            without_appimage(&mut cmd);
            if cmd.status().is_ok_and(|s| s.success()) {
                return Ok(());
            }
        }
        Err(String::from("nothing on this computer opens web pages").into())
    })
    .await
}
