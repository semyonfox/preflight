use std::fs;
use std::path::{Path, PathBuf};

use crate::{Error, Result};

use super::{Form, Kind, Preset, bundled, parse, read};

/// ids of your own presets start with this, so none can hide a bundled one
const PREFIX: &str = "my-";

/// the presets a person made or was sent, one TOML file each
#[derive(Debug, Clone)]
pub struct Library {
    dir: PathBuf,
}

fn problem(name: &str, cause: impl Into<String>) -> Error {
    Error::Preset {
        path: name.to_string(),
        cause: cause.into(),
    }
}

fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    let out: String = out.chars().take(60).collect();
    match out.trim_end_matches('-') {
        "" => "preset".into(),
        s => s.into(),
    }
}

impl Library {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// `my-...` and nothing that could step out of the folder
    fn path(&self, id: &str) -> Result<PathBuf> {
        let safe = id.starts_with(PREFIX)
            && id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if safe {
            Ok(self.dir.join(format!("{id}.toml")))
        } else {
            Err(Error::UnknownPreset(id.to_string()))
        }
    }

    /// your presets by name. one that can't be read is left out rather than
    /// taking the rest with it
    pub fn list(&self) -> Vec<Preset> {
        let mut all: Vec<Preset> = fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .filter_map(|e| Some(e.ok()?.path()))
            .filter(|p| p.extension().is_some_and(|e| e == "toml"))
            .filter_map(|p| self.find(p.file_stem()?.to_str()?).ok())
            .collect();
        all.sort_by_key(|p| p.name.to_lowercase());
        all
    }

    fn find(&self, id: &str) -> Result<Preset> {
        let path = self.path(id)?;
        if !path.is_file() {
            return Err(Error::UnknownPreset(id.to_string()));
        }
        let mut p = read(&path)?;
        p.id = id.to_string();
        p.kind = Kind::Own;
        Ok(p)
    }

    pub fn load(&self, id: &str) -> Result<Preset> {
        match bundled().into_iter().find(|p| p.id == id) {
            Some(p) => Ok(p),
            None => self.find(id),
        }
    }

    fn free_id(&self, name: &str) -> Result<String> {
        let base = format!("{PREFIX}{}", slug(name));
        let mut id = base.clone();
        let mut n = 2;
        while self.path(&id)?.exists() {
            id = format!("{base}-{n}");
            n += 1;
        }
        Ok(id)
    }

    fn write(&self, p: &Preset) -> Result<()> {
        let text = toml::to_string_pretty(p).map_err(|e| problem(&p.name, e.to_string()))?;
        // read back before it replaces anything, so a bad number is an error
        // now and not a preset that has gone missing tomorrow
        parse(&text).map_err(|e| problem(&p.name, e))?;
        fs::create_dir_all(&self.dir)?;
        let path = self.path(&p.id)?;
        let partial = path.with_extension("part");
        fs::write(&partial, text)?;
        fs::rename(&partial, &path)?;
        Ok(())
    }

    fn taken(&self, name: &str, except: Option<&str>) -> bool {
        self.list()
            .iter()
            .any(|p| Some(p.id.as_str()) != except && p.name.eq_ignore_ascii_case(name))
    }

    /// saves a new preset, or over the one called `id`
    pub fn save(&self, form: &Form, id: Option<&str>) -> Result<Preset> {
        let name = form.name.trim();
        if name.is_empty() {
            return Err(problem("your preset", "give it a name first"));
        }
        if self.taken(name, id) {
            return Err(problem(name, "you already have a preset with this name"));
        }
        let mut p = match id {
            Some(id) => self.find(id)?,
            None => Preset {
                id: self.free_id(name)?,
                ..Preset::default()
            },
        };
        form.apply(&mut p);
        self.write(&p)?;
        self.find(&p.id)
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        Ok(fs::remove_file(self.path(id)?)?)
    }

    /// a file someone else can open, from any preset
    pub fn export(&self, id: &str, to: &Path) -> Result<()> {
        let p = self.load(id)?;
        let text = toml::to_string_pretty(&p).map_err(|e| problem(&p.name, e.to_string()))?;
        Ok(fs::write(to, text)?)
    }

    pub fn import(&self, from: &Path) -> Result<Preset> {
        let mut p = read(from)?;
        if p.name.trim().is_empty() {
            return Err(problem(&from.display().to_string(), "it has no name"));
        }
        let name = p.name.clone();
        let mut n = 2;
        while self.taken(&p.name, None) {
            p.name = format!("{name} ({n})");
            n += 1;
        }
        p.id = self.free_id(&p.name)?;
        p.kind = Kind::Own;
        self.write(&p)?;
        self.find(&p.id)
    }
}
