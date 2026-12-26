//! Library objects and clip decisions live in the shared data profile, never
//! the preview cache. Only names and opaque IDs cross the host boundary.
use oxy_media::video::Cube3d;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "contracts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct VideoLut {
    pub id: String,
    pub file_name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "contracts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub enum VideoLutIssue {
    Load,
    Apply,
    Save,
    Conflict,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "contracts", derive(ts_rs::TS))]
#[serde(rename_all = "camelCase")]
pub struct VideoLutState {
    pub revision: u64,
    pub requested_id: Option<String>,
    pub applied: Option<VideoLut>,
    pub pending: bool,
    pub issue: Option<VideoLutIssue>,
}

#[derive(Serialize, Deserialize)]
struct Entry {
    lut: VideoLut,
    digest: String,
}

impl Entry {
    fn new(file_name: String, bytes: &[u8]) -> Self {
        let digest = hex::encode(Sha256::digest(bytes));
        let id = hex::encode(
            Sha256::new()
                .chain_update(&digest)
                .chain_update(&file_name)
                .finalize(),
        );
        Self {
            lut: VideoLut { id, file_name },
            digest,
        }
    }
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "Invalid LUT entry")
}
pub(super) fn is_id(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().ok_or_else(invalid)?;
    fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(bytes)?;
    file.persist(path)?;
    Ok(())
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> io::Result<T> {
    let file = fs::File::open(path)?;
    if !file.metadata()?.is_file() || file.metadata()?.len() > 16384 {
        return Err(invalid());
    }
    Ok(serde_json::from_reader(file.take(16384))?)
}

#[derive(Clone, Default)]
pub struct VideoLuts(Option<Arc<PathBuf>>);

impl VideoLuts {
    pub(super) fn new(root: PathBuf) -> Self {
        Self(Some(Arc::new(root)))
    }
    fn root(&self) -> io::Result<&Path> {
        self.0.as_deref().map(PathBuf::as_path).ok_or_else(invalid)
    }
    fn entry(&self, id: &str) -> io::Result<Entry> {
        if !is_id(id) {
            return Err(invalid());
        }
        let e: Entry = read_json(&self.root()?.join("entries").join(format!("{id}.json")))?;
        if e.lut.id != id || !is_id(&e.digest) {
            return Err(invalid());
        }
        Ok(e)
    }
    /// Blocking. The path must come from a native picker.
    pub fn import(&self, path: &Path) -> io::Result<VideoLut> {
        let bytes = crate::files::read_video_lut(path)?;
        Cube3d::parse(&bytes)?;
        let name = path
            .file_name()
            .ok_or_else(invalid)?
            .to_string_lossy()
            .into_owned();
        let entry = Entry::new(name, &bytes);
        let root = self.root()?;
        // Content-addressed writes commute, including concurrent imports.
        write(
            &root.join("objects").join(format!("{}.cube", entry.digest)),
            &bytes,
        )?;
        write(
            &root.join("entries").join(format!("{}.json", entry.lut.id)),
            &serde_json::to_vec(&entry)?,
        )?;
        Ok(entry.lut)
    }
    pub fn list(&self) -> io::Result<Vec<VideoLut>> {
        let entries = match fs::read_dir(self.root()?.join("entries")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            result => result?,
        };
        let mut list = Vec::new();
        for file in entries {
            let name = file?.file_name();
            if let Some(id) = name.to_str().and_then(|s| s.strip_suffix(".json"))
                && let Ok(entry) = self.entry(id)
            {
                list.push(entry.lut);
            }
        }
        list.sort_by_cached_key(|v| (v.file_name.to_lowercase(), v.id.clone()));
        // Only disambiguate collisions. Keep the original filename on disk.
        for i in (1..list.len()).rev() {
            let first = list[..i]
                .partition_point(|v| v.file_name.to_lowercase() < list[i].file_name.to_lowercase());
            if first < i {
                list[i].file_name.push_str(&format!(" ({})", i - first + 1));
            }
        }
        Ok(list)
    }
    pub(super) fn load(&self, id: &str) -> io::Result<(VideoLut, Arc<Cube3d>)> {
        let entry = self.entry(id)?;
        let bytes = crate::files::read_video_lut(
            &self
                .root()?
                .join("objects")
                .join(format!("{}.cube", entry.digest)),
        )?;
        if Entry::new(entry.lut.file_name.clone(), &bytes).lut.id != id {
            return Err(invalid());
        }
        Ok((entry.lut, Arc::new(Cube3d::parse(&bytes)?)))
    }
    pub(super) fn clip(&self, key: &str) -> Option<Clip> {
        let path = self.0.as_ref()?.join("clips").join(format!("{key}.json"));
        Some(Clip {
            record: record(&path).ok(),
            path,
        })
    }
}

#[derive(Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    version: u64,
    lut_id: Option<String>,
}
fn record(path: &Path) -> io::Result<Record> {
    match read_json(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Record::default()),
        result => result,
    }
}

pub(super) struct Clip {
    path: PathBuf,
    record: Option<Record>,
}
impl Clip {
    pub fn selection(&self) -> Result<Option<String>, VideoLutIssue> {
        self.record
            .as_ref()
            .map(|r| r.lut_id.clone())
            .ok_or(VideoLutIssue::Load)
    }
    pub fn save(&mut self, id: Option<String>) -> Result<(), VideoLutIssue> {
        let save = || -> io::Result<bool> {
            let parent = self.path.parent().ok_or_else(invalid)?;
            fs::create_dir_all(parent)?;
            let guard = fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(self.path.with_extension("lock"))?;
            fs2::FileExt::try_lock_exclusive(&guard)?;
            let current = record(&self.path)?;
            if self.record.as_ref() != Some(&current) {
                return Ok(false);
            }
            let next = Record {
                version: current.version.checked_add(1).ok_or_else(invalid)?,
                lut_id: id,
            };
            write(&self.path, &serde_json::to_vec(&next)?)?;
            self.record = Some(next);
            Ok(true)
        };
        match save() {
            Ok(true) => Ok(()),
            Ok(false) => Err(VideoLutIssue::Conflict),
            Err(_) => Err(VideoLutIssue::Save),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_import_is_invisible_and_reimport_repairs_damaged_snapshot() {
        let dir = tempfile::tempdir().unwrap();
        let luts = VideoLuts::new(dir.path().join("library"));
        let path = dir.path().join("test.cube");
        fs::write(&path, "LUT_1D_SIZE 2").unwrap();
        assert!(luts.import(&path).is_err());
        assert!(luts.list().unwrap().is_empty());
        let data = format!("LUT_3D_SIZE 2\n{}", "1 0 0\n".repeat(8));
        fs::write(&path, &data).unwrap();
        let entry = luts.import(&path).unwrap();
        let digest = luts.entry(&entry.id).unwrap().digest;
        let object = luts
            .root()
            .unwrap()
            .join("objects")
            .join(format!("{digest}.cube"));
        fs::write(object, data.replace("1 0 0", "0 0 1")).unwrap();
        assert!(luts.load(&entry.id).is_err());
        assert_eq!(entry, luts.import(&path).unwrap());
        assert!(luts.load(&entry.id).is_ok());
    }

    #[test]
    fn one_library_independent_clip_choices_and_explicit_none() {
        let dir = tempfile::tempdir().unwrap();
        let luts = VideoLuts::new(dir.path().join("library"));
        let path = dir.path().join("海边 01.CUBE");
        let data = format!("TITLE \"ignore\"\nLUT_3D_SIZE 2\n{}", "1 0 0\n".repeat(8));
        fs::write(&path, &data).unwrap();
        let first = luts.import(&path).unwrap();
        assert_eq!(first.file_name, "海边 01.CUBE");
        assert_eq!(first, luts.import(&path).unwrap());
        fs::write(&path, data.replace("1 0 0", "0 1 0")).unwrap();
        let second = luts.import(&path).unwrap();
        assert_ne!(first.id, second.id);
        fs::remove_file(path).unwrap();
        assert_eq!(luts.list().unwrap().len(), 2);
        assert!(luts.load(&first.id).is_ok());
        assert!(luts.load("../test").is_err());
        let mut a = luts.clip("a").unwrap();
        let mut stale = luts.clip("a").unwrap();
        a.save(Some(first.id.clone())).unwrap();
        assert_eq!(stale.save(None), Err(VideoLutIssue::Conflict));
        assert_eq!(luts.clip("a").unwrap().selection(), Ok(Some(first.id)));
        assert_eq!(luts.clip("b").unwrap().selection(), Ok(None));
        a.save(None).unwrap();
        assert_eq!(luts.clip("a").unwrap().selection(), Ok(None));
    }
}
