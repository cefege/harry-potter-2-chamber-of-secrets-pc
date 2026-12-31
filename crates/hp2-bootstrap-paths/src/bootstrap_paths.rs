//! Pre-appInit path selection and overlay identity policy. Unlike the import
//! manifest writer, this reader preserves the original bootstrap's permissive
//! JSON grammar (first duplicate member wins, saturated C integers, raw bytes).
use std::collections::BTreeMap;
#[cfg(unix)]
use std::ffi::OsStr;
use std::fs;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::ffi::OsStrExt;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};

type Bytes = Vec<u8>;
const MANIFEST: &[u8] = b"overlay-manifest.json";
const CHECKSUMS: &[u8] = b"overlay-checksums.txt";
pub const REASONS: [&[u8]; 8] = [
    b"",
    b"data.manifest_missing",
    b"data.checksums_missing",
    b"data.manifest_invalid",
    b"data.path_set_mismatch",
    b"data.size_mismatch",
    b"data.hash_mismatch",
    b"data.profile_unknown",
];
/// An indexed file whose contents were verified against the retail overlay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedRetailEntry {
    pub path: String,
    pub size: u64,
    pub sha256: [u8; 32],
}

/// A retail-only root and its fully verified, byte-sorted index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifiedRetail {
    root: PathBuf,
    entries: Vec<VerifiedRetailEntry>,
}

impl VerifiedRetail {
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn entries(&self) -> &[VerifiedRetailEntry] {
        &self.entries
    }
}

#[derive(Default)]
pub struct Outcome {
    pub success: bool,
    pub profile: i32,
    pub reason: usize,
    // canonical root, detail/error, retail, searched, prototype.
    pub verified_retail: Option<VerifiedRetail>,
    pub text: [Bytes; 5],
}
fn cat(parts: &[&[u8]]) -> Bytes {
    parts.concat()
}
fn cbytes(s: &[u8]) -> &[u8] {
    s.split(|b| *b == 0).next().unwrap_or_default()
}
fn path(s: &[u8]) -> &Path {
    os_path(cbytes(s)).map_or_else(|| Path::new(""), Path::new)
}
#[cfg(unix)]
fn os_path(bytes: &[u8]) -> Option<&OsStr> {
    Some(OsStr::from_bytes(bytes))
}
#[cfg(not(unix))]
fn os_path(bytes: &[u8]) -> Option<&str> {
    // Non-Unix callers enter through UTF-8 command arguments or indexed paths.
    // An invalid byte string cannot name a usable path on this boundary.
    std::str::from_utf8(bytes).ok()
}
#[cfg(unix)]
fn bytes(p: &Path) -> Bytes {
    p.as_os_str().as_bytes().to_vec()
}
#[cfg(not(any(unix, windows)))]
fn bytes(p: &Path) -> Bytes {
    p.to_str().unwrap_or("").as_bytes().to_vec()
}
/// A path that is not valid Unicode cannot be spelled for the engine and yields no bytes,
/// which every caller treats as an unusable directory.
#[cfg(windows)]
fn bytes(p: &Path) -> Bytes {
    p.to_str().map_or_else(Vec::new, windows_path_bytes)
}
/// The engine's spelling of a Windows path: forward slashes, without the verbatim prefix
/// `fs::canonicalize` adds (`\\?\C:\x` becomes `C:/x`, `\\?\UNC\server\share` becomes
/// `//server/share`). Other verbatim forms keep their prefix. Text is otherwise unchanged,
/// so accented user names and spaces survive.
#[cfg(any(windows, test))]
fn windows_path_bytes(path: &str) -> Bytes {
    let path = path.replace('\\', "/");
    if let Some(network) = path.strip_prefix("//?/UNC/") {
        return ["//", network].concat().into_bytes();
    }
    path.strip_prefix("//?/")
        .filter(|path| path.as_bytes().get(1) == Some(&b':'))
        .unwrap_or(&path)
        .as_bytes()
        .to_vec()
}
fn join(a: &[u8], b: &[u8]) -> Bytes {
    cat(&[
        a,
        if !a.is_empty() && a.last() != Some(&b'/') {
            b"/"
        } else {
            b""
        },
        b,
    ])
}
fn canonical(s: &[u8]) -> Option<Bytes> {
    canonical_path(s).map(|path| bytes(&path))
}

fn canonical_path(s: &[u8]) -> Option<PathBuf> {
    let p = path(s);
    if p.as_os_str().is_empty() {
        return None;
    }
    // weakly_canonical resolves the existing prefix and lexically normalizes
    // the remainder; canonicalize alone rejects missing/../existing.
    let mut prefix = PathBuf::new();
    let mut suffix = Vec::new();
    let mut missing = false;
    for component in p.components() {
        if !missing {
            let candidate = prefix.join(component);
            match fs::metadata(&candidate) {
                Ok(_) => {
                    prefix = candidate;
                    continue;
                }
                Err(e)
                    if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) =>
                {
                    missing = true
                }
                Err(_) => return None,
            }
        }
        suffix.push(component);
    }
    let mut resolved = if prefix.as_os_str().is_empty() {
        PathBuf::new()
    } else {
        fs::canonicalize(prefix).ok()?
    };
    // The unresolved suffix retains lexical directory terminators; an
    // entirely existing path goes through canonicalize and drops them.
    let raw = p.as_os_str().as_encoded_bytes();
    let trailing_directory = missing
        && (matches!(suffix.last(), Some(Component::ParentDir))
            || raw.ends_with(b"/")
            || raw.ends_with(b"/."));
    for component in suffix {
        match component {
            Component::CurDir => {}
            Component::ParentDir => match resolved.components().next_back() {
                Some(Component::Normal(_)) => {
                    resolved.pop();
                }
                Some(Component::RootDir) => {}
                _ => resolved.push(".."),
            },
            other => resolved.push(other),
        }
    }
    if resolved.as_os_str().is_empty() {
        resolved.push(".");
    } else if trailing_directory && resolved.file_name().is_some() {
        resolved.push("");
    }
    resolved.is_dir().then_some(resolved)
}
#[cfg(unix)]
fn readable(s: &[u8]) -> bool {
    fs::metadata(path(s)).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o444 != 0)
}
#[cfg(not(unix))]
fn readable(s: &[u8]) -> bool {
    path(s).is_file() && fs::File::open(path(s)).is_ok()
}
#[cfg(unix)]
fn writable(s: &[u8]) -> bool {
    fs::metadata(path(s)).is_ok_and(|m| {
        let p = m.permissions().mode();
        m.is_dir() && (p & 0o300 == 0o300 || p & 0o030 == 0o030 || p & 0o003 == 0o003)
    })
}
#[cfg(not(unix))]
fn writable(s: &[u8]) -> bool {
    fs::metadata(path(s)).is_ok_and(|metadata| metadata.is_dir() && !metadata.permissions().readonly())
}
#[cfg(unix)]
fn ensure(s: &[u8], mode: u32) -> bool {
    let p = path(s);
    if fs::create_dir(p).is_ok() {
        return fs::metadata(p)
            .and_then(|m| {
                fs::set_permissions(p, fs::Permissions::from_mode(m.permissions().mode() & mode))
            })
            .is_ok();
    }
    p.is_dir()
}
#[cfg(not(unix))]
fn ensure(s: &[u8], _mode: u32) -> bool {
    fs::create_dir(path(s)).is_ok() || path(s).is_dir()
}
fn tree(s: &[u8], mode: u32) -> bool {
    let p = path(s);
    if !p.is_absolute() {
        return false;
    }
    let mut current = PathBuf::new();
    for component in p.components() {
        current.push(component);
        #[cfg(windows)]
        if matches!(component, Component::Prefix(_)) {
            continue;
        }
        if !ensure(&bytes(&current), mode) {
            return false;
        }
    }
    true
}
fn env(name: &str) -> Option<Bytes> {
    std::env::var_os(name).map(|s| bytes(Path::new(&s)))
}
fn home() -> Option<Bytes> {
    #[cfg(target_os = "macos")]
    {
        canonical(&env("HOME")?)
    }
    #[cfg(windows)]
    {
        env("APPDATA").filter(|directory| path(directory).is_absolute())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        if let Some(xdg) = env("XDG_DATA_HOME").filter(|s| s.first() == Some(&b'/')) {
            return Some(xdg);
        }
        Some(join(&canonical(&env("HOME")?)?, b".local/share"))
    }
}
fn app_suffix() -> &'static [u8] {
    if cfg!(target_os = "macos") {
        b"Library/Application Support/Harry Potter 2"
    } else {
        b"harry-potter-2"
    }
}
fn conventional(home: &[u8], leaf: &[u8]) -> Bytes {
    join(&join(home, app_suffix()), leaf)
}

/// Windows keeps imported game data (hundreds of megabytes) in the machine-local
/// `%LOCALAPPDATA%\Harry Potter 2`, named like the macOS folder, rather than in the
/// roaming `%APPDATA%`. Saves and settings stay in `%APPDATA%\harry-potter-2\User`.
#[cfg(any(windows, test))]
const WINDOWS_DATA_FOLDER: &[u8] = b"Harry Potter 2";

/// Application folders that may hold imported `Data/...` roots, in lookup order: where
/// `hp2_import` installs, then an older location that is still read when data exists there.
#[derive(Debug, PartialEq, Eq)]
struct DataHomes {
    install: Bytes,
    legacy: Option<Bytes>,
}

impl DataHomes {
    /// `home` is the user base from [`home`] (`%APPDATA%` on Windows).
    fn new(home: &[u8]) -> Self {
        #[cfg(windows)]
        {
            let local = env("LOCALAPPDATA").filter(|directory| path(directory).is_absolute());
            Self::windows(home, local.as_deref())
        }
        #[cfg(not(windows))]
        {
            Self {
                install: join(home, app_suffix()),
                legacy: None,
            }
        }
    }

    /// Windows policy: `%LOCALAPPDATA%\Harry Potter 2`, falling back to the folder earlier
    /// builds used under `%APPDATA%`. Without a usable `%LOCALAPPDATA%` the earlier folder
    /// remains the only location, so nothing is installed where it would never be read.
    #[cfg(any(windows, test))]
    fn windows(roaming: &[u8], local: Option<&[u8]>) -> Self {
        let legacy = join(roaming, b"harry-potter-2");
        match local {
            Some(local) => Self {
                install: join(local, WINDOWS_DATA_FOLDER),
                legacy: Some(legacy),
            },
            None => Self {
                install: legacy,
                legacy: None,
            },
        }
    }

    fn install_dir(&self, leaf: &[u8]) -> Bytes {
        join(&self.install, leaf)
    }

    fn dirs(&self, leaf: &[u8]) -> impl Iterator<Item = Bytes> {
        std::iter::once(&self.install)
            .chain(&self.legacy)
            .map(move |home| join(home, leaf))
    }
}

/// Where `hp2_import --profile retail-only` should install the player's retail data:
/// the first location ordinary startup reads, and the one its guidance names.
pub fn retail_install_dir() -> Option<PathBuf> {
    let homes = DataHomes::new(&home()?);
    os_path(&homes.install_dir(b"Data/Retail")).map(PathBuf::from)
}
fn launcher(home: &[u8]) -> Option<Bytes> {
    let app = join(home, app_suffix());
    let user = join(&app, b"User");
    if !tree(&app, 0o755) || !ensure(&user, 0o700) {
        return None;
    }
    canonical(&user).filter(|s| writable(s))
}
fn active(user: &[u8]) -> Option<Bytes> {
    if !tree(user, 0o700) {
        return None;
    }
    let root = canonical(user).filter(|s| writable(s))?;
    for child in [b"Save".as_slice(), b"Save/cache", b"Cache"] {
        let p = join(&root, child);
        if !ensure(&p, 0o700) || !writable(&p) {
            return None;
        }
    }
    Some(root)
}
fn descendant(p: &[u8], parent: &[u8]) -> bool {
    p == parent
        || (p.starts_with(parent)
            && p.len() > parent.len()
            && (parent.len() == 1 || matches!(p[parent.len()], b'/' | b'\\')))
}
pub fn argument(argument: &[u8]) -> Option<usize> {
    argument
        .get(..9)
        .filter(|p| p.eq_ignore_ascii_case(b"-datadir="))
        .map(|_| 9)
}
fn report(reason: usize, detail: &[u8]) {
    let safe: Bytes = detail
        .iter()
        .map(|&b| if b < 32 || b == 127 { b' ' } else { b })
        .collect();
    let _ = std::io::stderr().write_all(&cat(&[
        b"HP2_DATA_IDENTITY_REJECT ",
        REASONS[reason],
        b" ",
        &safe,
        b"\n",
    ]));
}
fn stderr(s: &[u8]) {
    let _ = std::io::stderr().write_all(s);
}

// Keep members ordered, including duplicates: the original FindMember returns
// the first member, not the last one a generic JSON object map would retain.
enum Json {
    Other,
    Number(Option<i64>),
    String(Bytes),
    Array(Vec<Json>),
    Object(Vec<(Bytes, Json)>),
}
impl Json {
    fn member(&self, key: &[u8]) -> Option<&Json> {
        if let Self::Object(m) = self {
            m.iter().find(|(k, _)| k == key).map(|(_, v)| v)
        } else {
            None
        }
    }
    fn string(&self) -> Option<&[u8]> {
        if let Self::String(s) = self {
            Some(s)
        } else {
            None
        }
    }
    fn integer(&self) -> Option<i64> {
        if let Self::Number(n) = self { *n } else { None }
    }
}
struct Parser {
    data: Bytes,
    pos: usize,
}
impl Parser {
    fn peek(&self) -> u8 {
        self.data.get(self.pos).copied().unwrap_or(0)
    }
    fn whitespace(&mut self) {
        while matches!(self.peek(), b' ' | b'\t' | b'\n' | b'\r') {
            self.pos += 1;
        }
    }
    fn hex4(&mut self) -> Option<u32> {
        let mut n = 0;
        for _ in 0..4 {
            let digit = (self.peek() as char).to_digit(16)?;
            n = (n << 4) | digit;
            self.pos += 1;
        }
        Some(n)
    }
    fn string(&mut self) -> Result<Bytes, &'static str> {
        if self.peek() != b'"' {
            return Err("expected a JSON string");
        }
        self.pos += 1;
        let mut out = Vec::new();
        loop {
            let b = self.peek();
            if b == 0 {
                return Err("unterminated JSON string");
            }
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let escape = self.peek();
                    self.pos += 1;
                    match escape {
                        b'"' | b'\\' | b'/' => out.push(escape),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'n' => out.push(10),
                        b'r' => out.push(13),
                        b't' => out.push(9),
                        b'u' => {
                            let mut cp = self.hex4().ok_or("malformed JSON unicode escape")?;
                            if (0xd800..=0xdbff).contains(&cp)
                                && self.data.get(self.pos..self.pos + 2) == Some(b"\\u")
                            {
                                self.pos += 2;
                                let low = self
                                    .hex4()
                                    .filter(|v| (0xdc00..=0xdfff).contains(v))
                                    .ok_or("unpaired JSON surrogate escape")?;
                                cp = 0x10000 + ((cp - 0xd800) << 10) + low - 0xdc00;
                            }
                            // Deliberately also encodes lone surrogate code units.
                            if cp < 0x80 {
                                out.push(cp as u8);
                            } else if cp < 0x800 {
                                out.extend_from_slice(&[
                                    (0xc0 | cp >> 6) as u8,
                                    (0x80 | cp & 63) as u8,
                                ]);
                            } else if cp < 0x10000 {
                                out.extend_from_slice(&[
                                    (0xe0 | cp >> 12) as u8,
                                    (0x80 | (cp >> 6) & 63) as u8,
                                    (0x80 | cp & 63) as u8,
                                ]);
                            } else {
                                out.extend_from_slice(&[
                                    (0xf0 | cp >> 18) as u8,
                                    (0x80 | (cp >> 12) & 63) as u8,
                                    (0x80 | (cp >> 6) & 63) as u8,
                                    (0x80 | cp & 63) as u8,
                                ]);
                            }
                        }
                        _ => return Err("invalid JSON escape"),
                    }
                }
                _ => out.push(b),
            }
        }
    }
    fn value(&mut self) -> Result<Json, &'static str> {
        self.whitespace();
        match self.peek() {
            b'{' => {
                self.pos += 1;
                self.whitespace();
                let mut members = Vec::new();
                if self.peek() == b'}' {
                    self.pos += 1;
                    return Ok(Json::Object(members));
                }
                loop {
                    self.whitespace();
                    let key = self.string()?;
                    self.whitespace();
                    if self.peek() != b':' {
                        return Err("expected ':' in JSON object");
                    }
                    self.pos += 1;
                    members.push((key, self.value()?));
                    self.whitespace();
                    match self.peek() {
                        b',' => self.pos += 1,
                        b'}' => {
                            self.pos += 1;
                            return Ok(Json::Object(members));
                        }
                        _ => return Err("expected ',' or '}' in JSON object"),
                    }
                }
            }
            b'[' => {
                self.pos += 1;
                self.whitespace();
                let mut items = Vec::new();
                if self.peek() == b']' {
                    self.pos += 1;
                    return Ok(Json::Array(items));
                }
                loop {
                    items.push(self.value()?);
                    self.whitespace();
                    match self.peek() {
                        b',' => self.pos += 1,
                        b']' => {
                            self.pos += 1;
                            return Ok(Json::Array(items));
                        }
                        _ => return Err("expected ',' or ']' in JSON array"),
                    }
                }
            }
            b'"' => self.string().map(Json::String),
            b't' | b'f' | b'n' => {
                let literal: &[u8] = match self.peek() {
                    b't' => b"true",
                    b'f' => b"false",
                    _ => b"null",
                };
                if self.data.get(self.pos..self.pos + literal.len()) != Some(literal) {
                    return Err("malformed JSON literal");
                }
                self.pos += literal.len();
                Ok(Json::Other)
            }
            #[cfg(unix)]
            b'-' | b'0'..=b'9' => {
                // libc is the native numeric-conversion leaf, not a JSON parser.
                let start = unsafe { self.data.as_ptr().add(self.pos).cast::<libc::c_char>() };
                let mut end = std::ptr::null_mut();
                let integer = unsafe { libc::strtoll(start, &mut end, 10) };
                if end.cast_const() == start {
                    return Err("malformed JSON number");
                }
                let integral = !matches!(unsafe { *end } as u8, b'.' | b'e' | b'E');
                if !integral {
                    unsafe {
                        libc::strtod(start, &mut end);
                    }
                }
                self.pos += unsafe { end.offset_from(start) } as usize;
                Ok(Json::Number(integral.then_some(integer)))
            }
            #[cfg(not(unix))]
            b'-' | b'0'..=b'9' => self.portable_number(),
            _ => Err("expected a JSON value"),
        }
    }
    #[cfg(any(not(unix), test))]
    fn portable_number(&mut self) -> Result<Json, &'static str> {
        let negative = self.peek() == b'-';
        self.pos += usize::from(negative);
        if !self.peek().is_ascii_digit() {
            return Err("malformed JSON number");
        }
        let mut integer = 0_i64;
        while self.peek().is_ascii_digit() {
            let digit = i64::from(self.peek() - b'0');
            integer = integer.saturating_mul(10);
            integer = if negative {
                integer.saturating_sub(digit)
            } else {
                integer.saturating_add(digit)
            };
            self.pos += 1;
        }
        let integral = !matches!(self.peek(), b'.' | b'e' | b'E');
        if self.peek() == b'.' {
            self.pos += 1;
            while self.peek().is_ascii_digit() {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), b'e' | b'E') {
            let exponent = self.pos;
            self.pos += 1;
            if matches!(self.peek(), b'+' | b'-') {
                self.pos += 1;
            }
            if !self.peek().is_ascii_digit() {
                self.pos = exponent;
            }
            while self.peek().is_ascii_digit() {
                self.pos += 1;
            }
        }
        Ok(Json::Number(integral.then_some(integer)))
    }
    fn parse(contents: &[u8]) -> Result<Json, &'static str> {
        let mut data = cbytes(contents).to_vec();
        data.push(0);
        let mut p = Self { data, pos: 0 };
        let root = p.value()?;
        p.whitespace();
        if p.peek() != 0 {
            return Err("trailing characters after JSON document");
        }
        Ok(root)
    }
}
#[derive(Clone)]
struct Identity {
    size: u64,
    digest: Bytes,
}
type Index = BTreeMap<Bytes, Identity>;
type Reject = (usize, Bytes);
fn reject(reason: usize, detail: &[u8]) -> Reject {
    (reason, detail.to_vec())
}
fn safe(p: &[u8]) -> bool {
    !p.is_empty()
        && !p.contains(&b'\\')
        && p.split(|b| *b == b'/')
            .all(|c| !c.is_empty() && c != b"." && c != b"..")
}
fn hex(s: &[u8]) -> bool {
    s.len() == 64 && s.iter().all(u8::is_ascii_hexdigit)
}
fn manifest(contents: &[u8]) -> Result<(i32, Index), Reject> {
    let root = Parser::parse(contents).map_err(|e| {
        (
            3,
            cat(&[b"overlay-manifest.json is not valid JSON: ", e.as_bytes()]),
        )
    })?;
    if !root
        .member(b"schema_version")
        .and_then(Json::integer)
        .is_some_and(|n| (2..=3).contains(&n))
    {
        return Err(reject(
            3,
            b"overlay-manifest.json has a missing or unsupported schema_version",
        ));
    }
    let profile = root
        .member(b"profile")
        .and_then(Json::string)
        .ok_or_else(|| reject(7, b"overlay-manifest.json has no string profile"))?;
    let profile = match profile {
        b"safe" => 2,
        b"full" => 3,
        b"retail-only" => 4,
        _ => return Err((7, cat(&[b"unknown overlay profile: ", profile]))),
    };
    let entries = match root.member(b"entries") {
        Some(Json::Array(a)) if !a.is_empty() => a,
        _ => {
            return Err(reject(
                3,
                b"overlay-manifest.json has no non-empty entries array",
            ));
        }
    };
    let mut index = Index::new();
    for entry in entries {
        if !matches!(entry, Json::Object(_)) {
            return Err(reject(3, b"overlay manifest entry is not an object"));
        }
        let p = entry
            .member(b"path")
            .and_then(Json::string)
            .filter(|s| safe(s))
            .ok_or_else(|| reject(3, b"overlay manifest entry has a missing or unsafe path"))?;
        let size = entry
            .member(b"size")
            .and_then(Json::integer)
            .filter(|n| *n >= 0)
            .ok_or_else(|| {
                (
                    3,
                    cat(&[b"overlay manifest entry ", p, b" has no integer size"]),
                )
            })? as u64;
        let digest = entry
            .member(b"sha256")
            .and_then(Json::string)
            .filter(|s| hex(s))
            .ok_or_else(|| {
                (
                    3,
                    cat(&[b"overlay manifest entry ", p, b" has a malformed sha256"]),
                )
            })?;
        if index
            .insert(
                p.to_vec(),
                Identity {
                    size,
                    digest: digest.to_ascii_lowercase(),
                },
            )
            .is_some()
        {
            return Err((3, cat(&[b"duplicate overlay manifest entry for path: ", p])));
        }
    }
    Ok((profile, index))
}
fn checksums(contents: &[u8]) -> Result<Index, Reject> {
    if contents.is_empty() {
        return Err(reject(2, b"overlay-checksums.txt is empty"));
    }
    if contents.last() != Some(&b'\n') {
        return Err(reject(
            2,
            b"overlay-checksums.txt does not end with a newline",
        ));
    }
    let mut index = Index::new();
    for (n, line) in contents[..contents.len() - 1]
        .split(|b| *b == b'\n')
        .enumerate()
    {
        let prefix = format!("checksum line {}", n + 1);
        let fail = |s: &[u8]| (2, cat(&[prefix.as_bytes(), s]));
        if line.contains(&b'\r') {
            return Err(fail(b" contains a carriage return"));
        }
        let fields: Vec<_> = line.split(|b| *b == b'\t').collect();
        if fields.len() != 3 {
            return Err(fail(b" is not '<path>\\t<size>\\t<sha256>'"));
        }
        let (p, size, digest) = (fields[0], fields[1], fields[2]);
        if !safe(p) {
            return Err(fail(b" has an unsafe path"));
        }
        if size.is_empty() {
            return Err(fail(b" has an empty size"));
        }
        if !size.iter().all(u8::is_ascii_digit) {
            return Err(fail(b" has a non-numeric size"));
        }
        if !hex(digest) {
            return Err(fail(b" has a malformed sha256"));
        }
        let size = size.iter().fold(0u64, |n, b| {
            n.saturating_mul(10).saturating_add((b - b'0') as u64)
        });
        if index
            .insert(
                p.to_vec(),
                Identity {
                    size,
                    digest: digest.to_ascii_lowercase(),
                },
            )
            .is_some()
        {
            return Err((2, cat(&[b"duplicate checksum line for path: ", p])));
        }
    }
    Ok(index)
}
fn verify(root: &[u8]) -> Result<(i32, Index), Reject> {
    let mp = join(root, MANIFEST);
    let cp = join(root, CHECKSUMS);
    if !readable(&mp) {
        return Err(reject(
            1,
            b"overlay-checksums.txt present without overlay-manifest.json",
        ));
    }
    if !readable(&cp) {
        return Err(reject(
            2,
            b"overlay-manifest.json without sibling overlay-checksums.txt",
        ));
    }
    let m = fs::read(path(&mp));
    let c = fs::read(path(&cp));
    let m = m.map_err(|_| reject(3, b"cannot read overlay-manifest.json"))?;
    let c = c.map_err(|_| reject(2, b"cannot read overlay-checksums.txt"))?;
    let (profile, m) = matched_index(&m, &c)?;
    // Report the first failure in byte order, independent of worker scheduling.
    let entries: Vec<(&Bytes, &Identity)> = m.iter().collect();
    let hashed: Vec<std::sync::OnceLock<Result<(u64, String), String>>> =
        entries.iter().map(|_| std::sync::OnceLock::new()).collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let hash_entries = || {
        loop {
            let index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some((p, _)) = entries.get(index) else { break };
            let filename = join(root, cbytes(p));
            let _ = hashed[index].set(hp2_file_hash::hash(path(&filename)));
        }
    };
    #[cfg(target_family = "wasm")]
    hash_entries();
    #[cfg(not(target_family = "wasm"))]
    {
        let workers = std::thread::available_parallelism()
            .map_or(1, std::num::NonZeroUsize::get)
            .min(8)
            .min(entries.len().max(1));
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(hash_entries);
            }
        });
    }
    for ((p, entry), result) in entries.iter().zip(&hashed) {
        let (size, digest) = result
            .get()
            .and_then(|result| result.as_ref().ok())
            .ok_or_else(|| (4, cat(&[b"overlay entry missing from tree: ", p])))?;
        verify_identity(p, entry, *size, digest)?;
    }
    Ok((profile, m))
}

fn matched_index(manifest_contents: &[u8], checksum_contents: &[u8]) -> Result<(i32, Index), Reject> {
    let (profile, m) = manifest(manifest_contents)?;
    let c = checksums(checksum_contents)?;
    // Index disagreements take precedence over a path-set difference, even if
    // the differing key sorts earlier. Both native maps are byte-ordered.
    for (p, a) in &m {
        if let Some(b) = c.get(p) {
            if a.size != b.size {
                return Err((
                    5,
                    cat(&[
                        b"index disagreement for ",
                        p,
                        format!(": manifest size {} vs checksums size {}", a.size, b.size)
                            .as_bytes(),
                    ]),
                ));
            }
            if a.digest != b.digest {
                return Err((
                    6,
                    cat(&[
                        b"index disagreement for ",
                        p,
                        b": manifest sha256 differs from checksums sha256",
                    ]),
                ));
            }
        }
    }
    let mo: Vec<&[u8]> = m
        .keys()
        .filter(|p| !c.contains_key(*p))
        .take(3)
        .map(Vec::as_slice)
        .collect();
    let co: Vec<&[u8]> = c
        .keys()
        .filter(|p| !m.contains_key(*p))
        .take(3)
        .map(Vec::as_slice)
        .collect();
    if !mo.is_empty() || !co.is_empty() {
        return Err((
            4,
            cat(&[
                b"manifest paths: [",
                &mo.join(b", ".as_slice()),
                b"]; checksums paths: [",
                &co.join(b", ".as_slice()),
                b"]",
            ]),
        ));
    }
    Ok((profile, m))
}

fn verify_identity(p: &[u8], entry: &Identity, size: u64, digest: &str) -> Result<(), Reject> {
    if size != entry.size {
        return Err((
            5,
            cat(&[
                b"size mismatch for ",
                p,
                format!(": expected {}, found {}", entry.size, size).as_bytes(),
            ]),
        ));
    }
    if digest.as_bytes() != entry.digest {
        return Err((
            6,
            cat(&[
                b"sha256 mismatch for ",
                p,
                b": expected ",
                &entry.digest,
                b", found ",
                digest.as_bytes(),
            ]),
        ));
    }
    Ok(())
}

/// Verifies an imported retail overlay one file at a time from host-supplied bytes.
///
/// The host can load each requested path asynchronously, then release its buffer
/// after verification. This does not install a filesystem root for the engine.
pub struct RetailByteVerifier {
    remaining: std::iter::Peekable<std::collections::btree_map::IntoIter<Bytes, Identity>>,
}

impl RetailByteVerifier {
    /// Checks the profile and agreement between the manifest and checksum index.
    ///
    /// # Errors
    /// Rejects invalid metadata, non-retail profiles, and unusable indexed paths.
    pub fn new(manifest: &[u8], checksums: &[u8]) -> Result<Self, String> {
        let (profile, index) = matched_index(manifest, checksums).map_err(identity_error)?;
        if profile != 4 {
            return Err("expected a retail-only overlay".into());
        }
        if !index.contains_key(b"System/Default.ini".as_slice()) {
            return Err("retail overlay does not index System/Default.ini".into());
        }
        for path in index.keys() {
            let valid = std::str::from_utf8(path)
                .is_ok_and(|path| !path.chars().any(char::is_control));
            if !valid {
                return Err("retail overlay entry path is not safe UTF-8".into());
            }
        }
        Ok(Self {
            remaining: index.into_iter().peekable(),
        })
    }

    /// Returns the next indexed path, or `None` when every file is verified.
    pub fn next_path(&mut self) -> Option<&str> {
        self.remaining
            .peek()
            .and_then(|(path, _)| std::str::from_utf8(path).ok())
    }

    /// Verifies the bytes for the current path before advancing the cursor.
    ///
    /// # Errors
    /// Rejects a wrong path, size, or digest without advancing.
    pub fn verify_next(&mut self, path: &str, content: &[u8]) -> Result<(), String> {
        let Some((expected, identity)) = self.remaining.peek() else {
            return Err("all retail overlay entries are already verified".into());
        };
        if path.as_bytes() != expected {
            return Err(format!("unexpected retail overlay path: {path}"));
        }
        let digest = hp2_file_hash::hash_bytes(content);
        verify_identity(expected, identity, content.len() as u64, &digest).map_err(identity_error)?;
        self.remaining.next();
        Ok(())
    }
}

fn identity_error((reason, detail): Reject) -> String {
    format!(
        "{}: {}",
        String::from_utf8_lossy(REASONS[reason]),
        String::from_utf8_lossy(&detail),
    )
}

pub fn validate(candidate: &[u8]) -> Outcome {
    let mut out = Outcome::default();
    let Some(root_path) = canonical_path(candidate) else {
        out.text[1] = b"candidate does not name an existing directory".to_vec();
        return out;
    };
    let root = bytes(&root_path);
    if !readable(&join(&root, b"System/Default.ini")) {
        out.text[1] = b"expected a readable System/Default.ini".to_vec();
        return out;
    }
    if !readable(&join(&root, MANIFEST)) && !readable(&join(&root, CHECKSUMS)) {
        out.profile = 1;
        out.text[1] = b"legacy development root accepted by System/Default.ini".to_vec();
    } else {
        match verify(&root) {
            Ok((profile, index)) => {
                if profile == 4 {
                    let mut entries = Vec::with_capacity(index.len());
                    for (p, identity) in index {
                        let path = String::from_utf8(p)
                            .map_err(|_| reject(3, b"retail overlay entry path is not valid UTF-8"));
                        let path = match path {
                            Ok(path) if !path.chars().any(char::is_control) => path,
                            _ => {
                                let (reason, detail) = reject(3, b"retail overlay entry path is not safe UTF-8");
                                report(reason, &detail);
                                out.reason = reason;
                                out.text[1] = detail;
                                return out;
                            }
                        };
                        let mut sha256 = [0; 32];
                        for (byte, pair) in sha256.iter_mut().zip(identity.digest.as_chunks::<2>().0) {
                            let digit = |c: u8| if c <= b'9' { c - b'0' } else { c - b'a' + 10 };
                            *byte = digit(pair[0]) * 16 + digit(pair[1]);
                        }
                        entries.push(VerifiedRetailEntry { path, size: identity.size, sha256 });
                    }
                    out.verified_retail = Some(VerifiedRetail {
                        // Windows' engine path spelling omits the native canonical prefix.
                        root: root_path,
                        entries,
                    });
                }
                out.profile = profile;
                out.text[1] = b"overlay identity verified".to_vec();
            }
            Err((reason, detail)) => {
                report(reason, &detail);
                out.reason = reason;
                out.text[1] = detail;
                return out;
            }
        }
    }
    out.success = true;
    out.text[0] = root;
    out
}
fn validation_error(out: &Outcome) -> Bytes {
    if out.reason != 0 {
        cat(&[
            b"data identity rejected: ",
            REASONS[out.reason],
            b": ",
            &out.text[1],
        ])
    } else {
        out.text[1].clone()
    }
}
fn discover(suffixes: &[&[u8]]) -> Option<Bytes> {
    let mut current = std::env::current_dir().ok()?;
    loop {
        for suffix in suffixes {
            let out = validate(&join(&bytes(&current), suffix));
            if out.success {
                return Some(out.text[0].clone());
            }
        }
        if !current.pop() {
            return None;
        }
    }
}
fn external(home: &[u8], suffixes: &[&[u8]]) -> Option<Bytes> {
    let homes = DataHomes::new(home);
    for suffix in suffixes {
        for candidate in homes.dirs(suffix) {
            let mut out = validate(&candidate);
            if out.success {
                return Some(std::mem::take(&mut out.text[0]));
            }
        }
    }
    None
}
// Ordinary startup admits only checksummed retail-only overlays. Development
// roots remain available through an explicit -datadir, never as a fallback.
fn default_retail(home: &[u8]) -> Option<Outcome> {
    for candidate in DataHomes::new(home).dirs(b"Data/Retail") {
        let installed = validate(&candidate);
        if installed.success && installed.profile == 4 {
            return Some(installed);
        }
    }
    let mut current = std::env::current_dir().ok()?;
    loop {
        let candidate = validate(&join(&bytes(&current), b"out/retail-data"));
        if candidate.success && candidate.profile == 4 {
            return Some(candidate);
        }
        if !current.pop() {
            return None;
        }
    }
}

fn install<F: FnMut(&[u8], &[u8]) -> i32>(
    data: &[u8],
    user: &[u8],
    installer: &mut F,
) -> Result<bool, Bytes> {
    if descendant(data, user) || descendant(user, data) {
        return Err(b"data and user directories must be separate".to_vec());
    }
    let system = canonical(&join(data, b"System"))
        .ok_or_else(|| b"could not canonicalize the validated System directory".to_vec())?;
    let mut base = join(&system, b"");
    let mut user = join(user, b"");
    base.push(0);
    user.push(0);
    match installer(&base, &user) {
        1 => Ok(true),
        -1 => Ok(false),
        _ => Err(b"filesystem paths are not valid UTF-8".to_vec()),
    }
}
/// Operations correspond to the stable native public API; only the typed
/// TCHAR conversion and publication leaf remains native. -1 stops on its
/// captured exception, which the native caller rethrows after this returns.
/// Installer spans include the terminating NUL and remain live for the call.
pub fn run<F: FnMut(&[u8], &[u8]) -> i32>(
    operation: u32,
    first: &[u8],
    second: &[u8],
    args: &[&[u8]],
    mut installer: F,
) -> Outcome {
    if operation == 1 {
        return validate(first);
    }
    let mut out = Outcome::default();
    match operation {
        2 | 3 => {
            let mut validated = validate(first);
            if !validated.success {
                out.text[1] = validation_error(&validated);
                return out;
            }
            if operation == 2 {
                out.success = true;
                out.verified_retail = validated.verified_retail.take();
                out.text[0] = validated.text[0].clone();
                return out;
            }
            if second.is_empty() || !path(second).is_absolute() {
                out.text[1] = b"user directory must be an absolute path".to_vec();
                return out;
            }
            let Some(user) = active(second) else {
                out.text[1] = b"could not create writable user directory".to_vec();
                return out;
            };
            match install(&validated.text[0], &user, &mut installer) {
                Ok(ok) => out.success = ok,
                Err(e) => out.text[1] = e,
            }
            if out.success {
                out.verified_retail = validated.verified_retail.take();
            }
        }
        4 => {
            let Some(home) = home() else {
                out.text[1] = b"HOME does not name an existing directory".to_vec();
                return out;
            };
            if let Some(root) = launcher(&home) {
                out.success = true;
                out.text[0] = root;
            } else {
                out.text[1] = b"could not create writable launcher directory".to_vec();
            }
        }
        5 | 6 => {
            if let Some(home) = home() {
                out.success = true;
                out.text[0] = DataHomes::new(&home).install_dir(if operation == 5 {
                    b"Data/Retail"
                } else {
                    b"Data/Prototype"
                });
            }
        }
        7 | 8 => {
            let selected = if operation == 8 {
                discover(&[b"HarryPotter2/Unreal"])
                    .or_else(|| external(&home()?, &[b"Data/Prototype"]))
                    .map(|root| {
                        let mut result = Outcome::default();
                        result.text[0] = root;
                        result
                    })
            } else {
                home().and_then(|h| default_retail(&h))
            };
            if let Some(mut selected) = selected {
                out.success = true;
                out.text[0] = std::mem::take(&mut selected.text[0]);
                out.verified_retail = selected.verified_retail;
            }
        }
        0 => {
            let explicit = args
                .iter()
                .skip(1)
                .find_map(|arg| argument(arg).map(|n| &arg[n..]));
            let Some(home) = home() else {
                stderr(b"hp2: local application data directory is unavailable\n");
                return out;
            };
            let data = DataHomes::new(&home);
            out.text[2] = data.install_dir(b"Data/Retail");
            out.text[3] = data.install_dir(b"Data/Unreal");
            out.text[4] = data.install_dir(b"Data/Prototype");
            let Some(user) = launcher(&home).and_then(|u| active(&u)) else {
                stderr(&cat(&[
                    b"hp2: could not create writable user directory '",
                    &conventional(&home, b"User"),
                    b"'\n",
                ]));
                return out;
            };
            let selected = if let Some(candidate) = explicit {
                let validated = validate(candidate);
                if !validated.success {
                    stderr(&cat(&[
                        b"hp2: invalid -datadir '",
                        candidate,
                        if validated.reason != 0 {
                            b"': refused by data identity verification\n"
                        } else {
                            b"': expected a readable System/Default.ini\n"
                        },
                    ]));
                    stderr(&cat(&[
                        b"hp2: import your retail copy with hp2_import --profile retail-only --output \"",
                        &out.text[2],
                        b"\" (see hp2_import --help).\n",
                    ]));
                    return out;
                }
                Some(validated)
            } else {
                default_retail(&home)
            };
            let Some(mut selected) = selected else {
                stderr(&cat(&[b"hp2: no verified retail game data installed; import your retail copy with hp2_import --profile retail-only --output \"", &out.text[2], b"\" (see hp2_import --help). Prototype data is never selected automatically.\n"]));
                return out;
            };
            match install(&selected.text[0], &user, &mut installer) {
                Ok(ok) => out.success = ok,
                Err(e) => stderr(&cat(&[b"hp2: ", &e, b"\n"])),
            }
            if out.success {
                out.verified_retail = selected.verified_retail.take();
            }
        }
        _ => {}
    }
    out
}

/// Active files and the platform user directory selected during runtime bootstrap.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeConfigurationPaths {
    pub user_root: PathBuf,
    pub system_ini: PathBuf,
    pub user_ini: PathBuf,
}

/// Resolves UCC's active INI files from the native appInit command-line rules,
/// installing shipped defaults when the active file is missing or stale.
///
/// The appInit TCHAR command line is UTF-8 encoded; its NUL terminator is optional.
pub fn runtime_configuration_paths(
    data_root: &Path,
    command_line: &[u8],
) -> Result<RuntimeConfigurationPaths, String> {
    let user = run(4, b"", b"", &[], |_, _| 0);
    if !user.success {
        return Err(String::from_utf8_lossy(&user.text[1]).into_owned());
    }
    let user_root = PathBuf::from(os_path(&user.text[0]).ok_or("invalid user directory encoding")?);
    let system_default = data_root.join("System").join("Default.ini");
    let user_default = data_root.join("System").join("DefUser.ini");
    let system = active_ini(command_line, b"INI=", user_root.join("HP.ini"))?;
    let user = active_ini(command_line, b"USERINI=", user_root.join("User.ini"))?;
    let system_changed = initialize_active_ini(&system_default, &system, false)?;
    initialize_active_ini(&user_default, &user, system_changed)?;
    Ok(RuntimeConfigurationPaths { user_root, system_ini: system, user_ini: user })
}

fn active_ini(command_line: &[u8], key: &[u8], default: PathBuf) -> Result<PathBuf, String> {
    let Some(value) = parse_command_value(command_line, key) else { return Ok(default) };
    if value.is_empty() {
        return Err(format!("empty {} command-line value", String::from_utf8_lossy(key)));
    }
    let path = PathBuf::from(os_path(value).ok_or("invalid INI path encoding")?);
    if path.is_absolute() { return Ok(path); }
    let base = std::env::current_dir().map_err(|error| format!("appBaseDir is unavailable: {error}"))?;
    Ok(base.join(path))
}
fn parse_command_value<'a>(command_line: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let end = command_line.iter().position(|byte| *byte == 0).unwrap_or(command_line.len());
    let source = &command_line[..end];
    let start = source.windows(key.len()).enumerate()
        .find(|(index, window)| {
            window.eq_ignore_ascii_case(key)
                && (*index == 0 || !source[*index - 1].is_ascii_alphanumeric())
        })
        .map(|(index, _)| index + key.len())?;
    let mut value = &source[start..];
    if value.first() == Some(&b'"') {
        value = &value[1..];
        let end = value.iter().position(|byte| *byte == b'"').unwrap_or(value.len());
        return Some(&value[..end]);
    }
    let end = value.iter().position(|byte| matches!(*byte, b' ' | b'\r' | b'\n' | b'\t' | b','))
        .unwrap_or(value.len());
    Some(&value[..end])
}

fn initialize_active_ini(default: &Path, active: &Path, force: bool) -> Result<bool, String> {
    let default_time = fs::metadata(default).and_then(|metadata| metadata.modified()).ok();
    let active_time = fs::metadata(active).and_then(|metadata| metadata.modified()).ok();
    let copy = force || active_time.is_none()
        || default_time.zip(active_time).is_some_and(|(default, active)| default > active);
    if !copy { return Ok(false); }
    let contents = fs::read(default).map_err(|error| {
        format!("required default configuration '{}' is unavailable: {error}", default.display())
    })?;
    fs::write(active, contents).map_err(|error| {
        format!("failed to initialize configuration '{}': {error}", active.display())
    })?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    struct Tree(PathBuf);
    impl Tree {
        fn new() -> Self {
            loop {
                let p = std::env::temp_dir().join(format!(
                    "hp2-bootstrap-{}-{}",
                    std::process::id(),
                    NEXT.fetch_add(1, Ordering::Relaxed)
                ));
                match fs::create_dir(&p) {
                    Ok(()) => return Self(p),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => panic!("{e}"),
                }
            }
        }
        fn put(&self, p: &str, content: &[u8]) {
            let p = self.0.join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, content).unwrap();
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    // The bootstrap publishes rejection detail on stderr and reads HOME/cwd;
    // serializing these tests keeps the stderr capture below deterministic
    // even when the harness runs tests concurrently.
    static SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    pub(super) fn serial() -> std::sync::MutexGuard<'static, ()> {
        SERIAL.lock().unwrap_or_else(|error| error.into_inner())
    }

    // Mirrors HP2DataProfileKind (HP2Paths.h:67).
    const DEVELOPMENT: i32 = 1;
    const SAFE: i32 = 2;
    const FULL: i32 = 3;
    const RETAIL_ONLY: i32 = 4;

    // StandardFiles() from DataIdentityTests.cpp:245.
    const DEFAULT_INI: &[u8] = b"[Engine.Engine]\r\nGameEngine=Engine.GameEngine\r\n";
    const ENTRY_MAP: &[u8] = b"fake map payload 1234567890\n";
    fn standard_files() -> [(&'static str, &'static [u8]); 2] {
        [("System/Default.ini", DEFAULT_INI), ("Maps/Entry.unr", ENTRY_MAP)]
    }

    // ManifestJson() from DataIdentityTests.cpp:186.
    fn manifest_json(files: &[(&str, &[u8])], profile: &str, schema_version: i32) -> Bytes {
        let mut json = b"{\n  \"entries\": [\n".to_vec();
        for (index, (path, content)) in files.iter().enumerate() {
            json.extend_from_slice(
                format!(
                    "    {{\"path\": \"{path}\", \"sha256\": \"{}\", \"size\": {}}}",
                    hp2_file_hash::hash_bytes(content),
                    content.len()
                )
                .as_bytes(),
            );
            if index + 1 < files.len() {
                json.push(b',');
            }
            json.push(b'\n');
        }
        json.extend_from_slice(
            format!("  ],\n  \"profile\": \"{profile}\",\n  \"schema_version\": {schema_version}\n}}\n")
                .as_bytes(),
        );
        json
    }

    // ChecksumsText() from DataIdentityTests.cpp:216: '<path>\t<size>\t<sha256>'
    // lines, LF-terminated, sorted by path bytes.
    fn checksums_text(files: &[(&str, &[u8])]) -> Bytes {
        let mut sorted = files.to_vec();
        sorted.sort_by(|a, b| a.0.cmp(b.0));
        let mut text = Bytes::new();
        for (path, content) in sorted {
            text.extend_from_slice(
                format!(
                    "{path}\t{}\t{}\n",
                    content.len(),
                    hp2_file_hash::hash_bytes(content)
                )
                .as_bytes(),
            );
        }
        text
    }

    // ExpectReason() from DataIdentityTests.cpp:87.
    fn expect_reason(outcome: &Outcome, reason: usize, code: &str, message: &str) {
        assert!(!outcome.success, "{message}");
        assert_eq!(REASONS[outcome.reason], code.as_bytes(), "{message}");
        assert_eq!(outcome.reason, reason, "{message}");
    }

    // CaptureStderr() from DataIdentityTests.cpp:260.
    #[cfg(unix)]
    fn capture_stderr<F: FnOnce()>(body: F) -> Bytes {
        use std::os::fd::AsRawFd;
        let file = std::env::temp_dir().join(format!(
            "hp2-bootstrap-stderr-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let handle = fs::File::create(&file).unwrap();
        let saved = unsafe { libc::dup(libc::STDERR_FILENO) };
        assert!(saved >= 0, "cannot duplicate stderr");
        assert!(
            unsafe { libc::dup2(handle.as_raw_fd(), libc::STDERR_FILENO) } >= 0,
            "cannot redirect stderr"
        );
        body();
        assert!(
            unsafe { libc::dup2(saved, libc::STDERR_FILENO) } >= 0,
            "cannot restore stderr"
        );
        unsafe { libc::close(saved) };
        drop(handle);
        let text = fs::read(&file).unwrap();
        let _ = fs::remove_file(&file);
        text
    }

    // CaptureStderr() for Windows: `std::io::stderr()` looks the standard-error handle
    // up on every write, so replacing the process handle captures the reject line.
    #[cfg(windows)]
    fn capture_stderr<F: FnOnce()>(body: F) -> Bytes {
        use std::ffi::c_void;
        use std::os::windows::io::AsRawHandle;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetStdHandle(kind: u32) -> *mut c_void;
            fn SetStdHandle(kind: u32, handle: *mut c_void) -> i32;
        }
        const STD_ERROR_HANDLE: u32 = -12_i32 as u32;
        const INVALID_HANDLE_VALUE: *mut c_void = -1_isize as *mut c_void;
        let file = std::env::temp_dir().join(format!(
            "hp2-bootstrap-stderr-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let handle = fs::File::create(&file).unwrap();
        // SAFETY: GetStdHandle only reads the process parameter block.
        let saved = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
        assert!(saved != INVALID_HANDLE_VALUE, "cannot read the stderr handle");
        // SAFETY: the file handle stays open until the saved handle is restored below.
        assert!(
            unsafe { SetStdHandle(STD_ERROR_HANDLE, handle.as_raw_handle()) } != 0,
            "cannot redirect stderr"
        );
        body();
        // SAFETY: `saved` is the process's own earlier standard-error handle (or null).
        assert!(
            unsafe { SetStdHandle(STD_ERROR_HANDLE, saved) } != 0,
            "cannot restore stderr"
        );
        drop(handle);
        let text = fs::read(&file).unwrap();
        let _ = fs::remove_file(&file);
        text
    }

    /// Every platform's user-base variable: HOME/XDG (macOS, Linux) and the Windows
    /// roaming and local application-data folders.
    const BASE_VARIABLES: [&str; 4] = ["HOME", "XDG_DATA_HOME", "APPDATA", "LOCALAPPDATA"];

    // HOME/XDG/APPDATA/cwd restoration for the PrepareHP2Paths contracts below.
    struct ProcessEnvironment {
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
        saved_cwd: PathBuf,
    }
    impl ProcessEnvironment {
        fn new() -> Self {
            Self {
                saved: BASE_VARIABLES
                    .iter()
                    .map(|name| (*name, std::env::var_os(name)))
                    .collect(),
                saved_cwd: std::env::current_dir().unwrap(),
            }
        }
        /// Points every platform base at `home`. Windows' local data base is `home/Local`,
        /// so data placed under `home/harry-potter-2` exercises its roaming fallback.
        fn set_home(home: &Path) {
            // Linux uses explicit XDG data home; both platform bases are fixture-owned.
            unsafe {
                std::env::set_var("HOME", home);
                std::env::set_var("XDG_DATA_HOME", home);
                std::env::set_var("APPDATA", home);
                std::env::set_var("LOCALAPPDATA", home.join("Local"));
            }
        }
        fn set_cwd(cwd: &Path) {
            std::env::set_current_dir(cwd).unwrap();
        }
    }
    impl Drop for ProcessEnvironment {
        fn drop(&mut self) {
            for (name, value) in &self.saved {
                match value {
                    Some(value) => unsafe { std::env::set_var(name, value) },
                    None => unsafe { std::env::remove_var(name) },
                }
            }
            let _ = std::env::set_current_dir(&self.saved_cwd);
        }
    }

    /// The application folder under a fixture home, as `conventional` spells it.
    fn app_folder(home: &Path) -> PathBuf {
        home.join(std::str::from_utf8(app_suffix()).expect("ASCII application folder"))
    }

    /// Writes a consistent retail-only overlay of `standard_files()` into `root`.
    fn put_retail(root: &Path) {
        let files = standard_files();
        for (relative, content) in files {
            let destination = root.join(relative);
            fs::create_dir_all(destination.parent().unwrap()).unwrap();
            fs::write(destination, content).unwrap();
        }
        fs::write(
            root.join("overlay-manifest.json"),
            manifest_json(&files, "retail-only", 3),
        )
        .unwrap();
        fs::write(root.join("overlay-checksums.txt"), checksums_text(&files)).unwrap();
    }

    /// The System directory `run(0)` publishes for a fixture home, or `None` on failure.
    fn startup_system(home: &Path) -> Option<Bytes> {
        let environment = ProcessEnvironment::new();
        ProcessEnvironment::set_home(home);
        ProcessEnvironment::set_cwd(home);
        let mut selected = None;
        let outcome = run(0, b"", b"", &[b"hp2-game"], |system, _| {
            selected = Some(cbytes(system).to_vec());
            1
        });
        drop(environment);
        selected.filter(|_| outcome.success && outcome.verified_retail.is_some())
    }

    fn system_of(root: &Path) -> Bytes {
        join(&bytes(&fs::canonicalize(root.join("System")).unwrap()), b"")
    }

    #[test]
    fn windows_data_prefers_local_app_data_and_still_reads_the_roaming_folder() {
        let homes = DataHomes::windows(
            "C:/Users/Zoë Ångström/AppData/Roaming".as_bytes(),
            Some("C:/Users/Zoë Ångström/AppData/Local".as_bytes()),
        );
        assert_eq!(
            homes.install_dir(b"Data/Retail"),
            "C:/Users/Zoë Ångström/AppData/Local/Harry Potter 2/Data/Retail".as_bytes()
        );
        assert_eq!(
            homes.dirs(b"Data/Retail").collect::<Vec<_>>(),
            [
                "C:/Users/Zoë Ångström/AppData/Local/Harry Potter 2/Data/Retail".as_bytes(),
                "C:/Users/Zoë Ångström/AppData/Roaming/harry-potter-2/Data/Retail".as_bytes(),
            ],
            "install location first, earlier location second"
        );
        let without_local = DataHomes::windows(b"C:/Users/x/AppData/Roaming", None);
        assert_eq!(
            without_local.install_dir(b"Data/Retail"),
            b"C:/Users/x/AppData/Roaming/harry-potter-2/Data/Retail"
        );
        assert_eq!(
            without_local.dirs(b"Data/Retail").count(),
            1,
            "no duplicate lookup without LOCALAPPDATA"
        );
    }

    #[test]
    fn windows_path_spelling_drops_only_the_canonical_verbatim_prefix() {
        let cases: [(&str, &str); 7] = [
            (
                r"\\?\C:\Users\Zoë Ångström\AppData\Local\Harry Potter 2",
                "C:/Users/Zoë Ångström/AppData/Local/Harry Potter 2",
            ),
            (
                r"\\?\UNC\server\share\Harry Potter 2",
                "//server/share/Harry Potter 2",
            ),
            (
                r"C:\Program Files\Harry Potter 2\",
                "C:/Program Files/Harry Potter 2/",
            ),
            (r"\\server\share\x", "//server/share/x"),
            // A volume GUID path has no drive letter: it keeps its prefix.
            (r"\\?\Volume{0b1c2d3e}\Games", "//?/Volume{0b1c2d3e}/Games"),
            (r"D:\長い名前\ゲーム", "D:/長い名前/ゲーム"),
            ("relative\\Data", "relative/Data"),
        ];
        for (native, engine) in cases {
            assert_eq!(windows_path_bytes(native), engine.as_bytes(), "{native}");
        }
    }

    #[test]
    fn retail_install_dir_is_the_first_startup_location_and_import_guidance() {
        let _serial = serial();
        let tree = Tree::new();
        let home = tree.0.join("Hôme with spaces");
        fs::create_dir_all(&home).unwrap();
        let environment = ProcessEnvironment::new();
        ProcessEnvironment::set_home(&home);
        let guidance = run(5, b"", b"", &[], |_, _| 0);
        let install = retail_install_dir().expect("retail install directory");
        let failed = run(0, b"", b"", &[b"hp2-game"], |_, _| 1);
        drop(environment);
        assert!(guidance.success);
        assert_eq!(bytes(&install), guidance.text[0]);
        assert_eq!(
            failed.text[2], guidance.text[0],
            "startup guidance names the install directory"
        );
        // macOS resolves HOME; Linux and Windows use their base variables as given.
        let base = if cfg!(target_os = "macos") {
            fs::canonicalize(&home).unwrap()
        } else {
            home.clone()
        };
        let expected = if cfg!(windows) {
            base.join("Local")
                .join("Harry Potter 2")
                .join("Data")
                .join("Retail")
        } else {
            app_folder(&base).join("Data").join("Retail")
        };
        assert_eq!(bytes(&install), bytes(&expected));
    }

    #[test]
    fn startup_reads_the_installed_and_earlier_data_folders_in_order() {
        let _serial = serial();
        let tree = Tree::new();
        let home = tree.0.join("Ünïcode home");
        fs::create_dir_all(&home).unwrap();
        // Data where earlier Windows builds installed it (the only location elsewhere).
        let earlier = app_folder(&home).join("Data/Retail");
        put_retail(&earlier);
        assert_eq!(startup_system(&home), Some(system_of(&earlier)));
        if cfg!(windows) {
            let local = home
                .join("Local")
                .join("Harry Potter 2")
                .join("Data")
                .join("Retail");
            put_retail(&local);
            assert_eq!(
                startup_system(&home),
                Some(system_of(&local)),
                "the install location wins"
            );
            fs::remove_dir_all(&earlier).unwrap();
            assert_eq!(startup_system(&home), Some(system_of(&local)));
        }
    }

    #[test]
    fn weak_canonical_preserves_unresolved_directory_terminators() {
        let tree = Tree::new();
        tree.put("legacy/System/Default.ini", b"[Core]\n");
        // Both normalized directory targets are valid legacy data roots.
        tree.put("legacy/System/System/Default.ini", b"[Core]\n");
        let root = bytes(&fs::canonicalize(tree.0.join("legacy")).unwrap());
        let cases: &[(&[u8], &[u8], bool)] = &[
            (b"", b"", false),
            (b"/", b"", false),
            (b"/missing/..", b"", true),
            (b"/missing/../.", b"", true),
            (b"/missing/../System", b"/System", false),
            (b"/missing/../System/", b"/System", true),
            (b"/missing/../System/..", b"", true),
            (b"/System/..", b"", false),
        ];
        for &(suffix, child, trailing) in cases {
            let outcome = validate(&cat(&[&root, suffix]));
            assert!(outcome.success, "rejected suffix {suffix:?}");
            let mut expected = cat(&[&root, child]);
            if trailing {
                expected.push(b'/');
            }
            assert_eq!(outcome.text[0], expected, "suffix {suffix:?}");
        }
    }

    #[test]
    fn native_json_first_member_and_byte_escape_contract() {
        let root = Parser::parse(br#"{"n":02,"n":9,"raw":"\ud800","max":999999999999999999999}"#)
            .unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(root.member(b"n").and_then(Json::integer), Some(2));
        assert_eq!(root.member(b"max").and_then(Json::integer), Some(i64::MAX));
        assert_eq!(
            root.member(b"raw").and_then(Json::string),
            Some([0xed, 0xa0, 0x80].as_slice())
        );
        assert!(Parser::parse(br#"{"raw":"\ud800\u0041"}"#).is_err());
    }

    #[test]
    fn portable_numbers_preserve_retail_integer_and_fraction_rules() {
        for input in [
            "3", "02", "-1", "999999999999999999999", "-999999999999999999999",
            "1.25", "1.", "1e+2", "-1.25e-2",
        ] {
            let mut parser = Parser { data: input.as_bytes().to_vec(), pos: 0 };
            let portable = parser.portable_number().expect("portable numeric token");
            let native = Parser::parse(input.as_bytes()).expect("native numeric token");
            assert_eq!(parser.pos, input.len(), "cursor for {input}");
            assert_eq!(portable.integer(), native.integer(), "integer result for {input}");
        }
    }
    #[test]
    fn retail_byte_verifier_keeps_the_current_file_on_failure() {
        let files: [(&str, &[u8]); 2] = [
            ("System/Default.ini", b"config"),
            ("Maps/startup.unr", b"map"),
        ];
        let manifest = manifest_json(&files, "retail-only", 3);
        let checksums = checksums_text(&files);
        let mut verifier = RetailByteVerifier::new(&manifest, &checksums)
            .expect("matching retail metadata");
        assert_eq!(verifier.next_path(), Some("Maps/startup.unr"));
        assert!(verifier.verify_next("System/Default.ini", b"config").is_err());
        assert!(verifier.verify_next("Maps/startup.unr", b"bad")
            .is_err_and(|error| error.starts_with("data.hash_mismatch:")));
        assert_eq!(verifier.next_path(), Some("Maps/startup.unr"));
        verifier.verify_next("Maps/startup.unr", b"map").expect("original map");
        verifier.verify_next("System/Default.ini", b"config").expect("original INI");
        assert_eq!(verifier.next_path(), None);
        assert!(RetailByteVerifier::new(&manifest, &checksums_text(&files[..1])).is_err());
    }

    #[test]
    fn verified_retail_exposes_only_verified_sorted_entries() {
        let _serial = serial();
        let tree = Tree::new();
        let files: [(&str, &[u8]); 2] = [
            ("System/Default.ini", b"abc"),
            ("Maps/A.utx", b""),
        ];
        for (name, content) in files {
            tree.put(name, content);
        }
        tree.put("overlay-manifest.json", &manifest_json(&files, "retail-only", 3));
        tree.put("overlay-checksums.txt", &checksums_text(&files));
        let root = bytes(&tree.0);
        let outcome = validate(&root);
        let verified = outcome.verified_retail.expect("retail index must be retained");
        assert_eq!(verified.root(), fs::canonicalize(&tree.0).unwrap());
        assert_eq!(verified.entries().iter().map(|entry| entry.path.as_str()).collect::<Vec<_>>(),
            ["Maps/A.utx", "System/Default.ini"]);
        assert_eq!(verified.entries()[1].size, 3);
        assert_eq!(verified.entries()[1].sha256, [
            0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea,
            0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22, 0x23,
            0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c,
            0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00, 0x15, 0xad,
        ]);
        assert!(run(2, &root, b"", &[], |_, _| 0).verified_retail.is_some());
        tree.put("System/Default.ini", b"xyz");
        let corrupt = validate(&root);
        assert!(!corrupt.success);
        assert!(corrupt.verified_retail.is_none());
        tree.put("System/Default.ini", b"abc");
        tree.put("overlay-checksums.txt", &checksums_text(&files[..1]));
        let mismatch = validate(&root);
        assert!(!mismatch.success);
        assert!(mismatch.verified_retail.is_none());
    }

    #[test]
    fn real_stream_identity_and_rejection_precedence() {
        let _serial = serial();
        let tree = Tree::new();
        let data = vec![b'x'; 262_147];
        tree.put("System/Default.ini", &data);
        let digest = hp2_file_hash::hash_bytes(&data);
        let manifest = format!(
            r#"{{"schema_version":2,"profile":"safe","entries":[{{"path":"System/Default.ini","size":{},"sha256":"{}"}}]}}"#,
            data.len(),
            digest
        );
        let checksum = format!("System/Default.ini\t{}\t{}\n", data.len(), digest);
        tree.put("overlay-manifest.json", manifest.as_bytes());
        tree.put("overlay-checksums.txt", checksum.as_bytes());
        let root = bytes(&tree.0);
        let accepted = validate(&root);
        assert!(accepted.success);
        assert_eq!(accepted.profile, 2);
        tree.put(
            "overlay-checksums.txt",
            format!(
                "a\t0\t{}\nSystem/Default.ini\t0\t{}\n",
                hp2_file_hash::hash_bytes(b""),
                digest
            )
            .as_bytes(),
        );
        let rejected = validate(&root);
        assert_eq!(rejected.reason, 5); // index size before earlier path-set difference
        tree.put("overlay-checksums.txt", checksum.as_bytes());
        let mut changed = data;
        changed[65_536] = b'z';
        tree.put("System/Default.ini", &changed);
        assert_eq!(validate(&root).reason, 6);
        changed.push(b'z');
        tree.put("System/Default.ini", &changed);
        assert_eq!(validate(&root).reason, 5);
    }

    #[test]
    fn legacy_root_without_overlay_files_selects_the_development_profile() {
        let _serial = serial();
        let tree = Tree::new();
        tree.put("System/Default.ini", b"[Engine.Engine]\n");
        let root = bytes(&tree.0);
        let outcome = validate(&root);
        assert!(outcome.success, "legacy root without overlay files is accepted");
        assert_eq!(
            outcome.profile, DEVELOPMENT,
            "legacy root reports the development profile"
        );
        assert!(outcome.verified_retail.is_none());
        assert_eq!(
            outcome.reason, 0,
            "accepted legacy root has no rejection reason code"
        );
        assert_eq!(REASONS[outcome.reason], b"");
        // ValidateHP2DataRoot (operation 2) keeps accepting legacy roots and
        // leaves the error string empty.
        let plain = run(2, &root, b"", &[], |_, _| 0);
        assert!(plain.success, "ValidateHP2DataRoot still accepts legacy roots");
        assert!(
            plain.text[1].is_empty(),
            "ValidateHP2DataRoot sets no error for accepted roots"
        );
    }

    #[test]
    fn directory_without_system_default_ini_is_refused_without_identity_reason() {
        let _serial = serial();
        let tree = Tree::new();
        let outcome = validate(&bytes(&tree.0));
        assert!(
            !outcome.success,
            "directory without System/Default.ini is refused"
        );
        assert_eq!(
            outcome.reason, 0,
            "non-data directory carries no identity reason code"
        );
    }

    #[test]
    fn stray_checksums_index_reports_data_manifest_missing() {
        let _serial = serial();
        let tree = Tree::new();
        let files = standard_files();
        for (p, content) in files {
            tree.put(p, content);
        }
        tree.put("overlay-checksums.txt", &checksums_text(&files));
        let outcome = validate(&bytes(&tree.0));
        expect_reason(
            &outcome,
            1,
            "data.manifest_missing",
            "stray checksums index reports data.manifest_missing",
        );
    }

    #[test]
    fn manifest_without_sibling_checksums_reports_data_checksums_missing() {
        let _serial = serial();
        let tree = Tree::new();
        let files = standard_files();
        for (p, content) in files {
            tree.put(p, content);
        }
        tree.put("overlay-manifest.json", &manifest_json(&files, "safe", 3));
        let outcome = validate(&bytes(&tree.0));
        expect_reason(
            &outcome,
            2,
            "data.checksums_missing",
            "manifest without checksums reports data.checksums_missing",
        );
    }

    #[test]
    fn malformed_and_unsupported_manifest_report_data_manifest_invalid() {
        let _serial = serial();
        let tree = Tree::new();
        let files = standard_files();
        for (p, content) in files {
            tree.put(p, content);
        }
        tree.put("overlay-checksums.txt", &checksums_text(&files));
        tree.put("overlay-manifest.json", b"{\"entries\": [ not json");
        let outcome = validate(&bytes(&tree.0));
        expect_reason(
            &outcome,
            3,
            "data.manifest_invalid",
            "malformed manifest reports data.manifest_invalid",
        );
        tree.put("overlay-manifest.json", &manifest_json(&files, "safe", 99));
        let outcome = validate(&bytes(&tree.0));
        expect_reason(
            &outcome,
            3,
            "data.manifest_invalid",
            "unsupported schema version reports data.manifest_invalid",
        );
    }

    #[test]
    fn unknown_overlay_profile_reports_data_profile_unknown() {
        let _serial = serial();
        let tree = Tree::new();
        let files = standard_files();
        for (p, content) in files {
            tree.put(p, content);
        }
        tree.put("overlay-checksums.txt", &checksums_text(&files));
        tree.put(
            "overlay-manifest.json",
            &manifest_json(&files, "prototype", 3),
        );
        let outcome = validate(&bytes(&tree.0));
        expect_reason(
            &outcome,
            7,
            "data.profile_unknown",
            "unknown profile reports data.profile_unknown",
        );
    }

    #[test]
    fn path_set_disagreement_reports_data_path_set_mismatch() {
        let _serial = serial();
        let tree = Tree::new();
        let files = standard_files();
        for (p, content) in files {
            tree.put(p, content);
        }
        // Checksums index loses Maps/Entry.unr.
        tree.put("overlay-checksums.txt", &checksums_text(&files[..1]));
        tree.put("overlay-manifest.json", &manifest_json(&files, "safe", 3));
        let outcome = validate(&bytes(&tree.0));
        expect_reason(
            &outcome,
            4,
            "data.path_set_mismatch",
            "path set mismatch between manifest and checksums is refused",
        );
    }

    #[test]
    fn truncated_overlay_file_reports_data_size_mismatch() {
        let _serial = serial();
        let tree = Tree::new();
        let files = standard_files();
        tree.put("System/Default.ini", DEFAULT_INI);
        tree.put("Maps/Entry.unr", &ENTRY_MAP[..ENTRY_MAP.len() - 4]);
        tree.put("overlay-checksums.txt", &checksums_text(&files));
        tree.put("overlay-manifest.json", &manifest_json(&files, "safe", 3));
        let outcome = validate(&bytes(&tree.0));
        expect_reason(
            &outcome,
            5,
            "data.size_mismatch",
            "size drift reports data.size_mismatch",
        );
    }

    #[test]
    fn same_length_corruption_reports_data_hash_mismatch_and_reject_line() {
        let _serial = serial();
        let files = standard_files();
        let mut corrupted = ENTRY_MAP.to_vec();
        corrupted[8] ^= 0x5a;
        let tree = Tree::new();
        tree.put("System/Default.ini", DEFAULT_INI);
        tree.put("Maps/Entry.unr", &corrupted);
        tree.put("overlay-checksums.txt", &checksums_text(&files));
        tree.put("overlay-manifest.json", &manifest_json(&files, "safe", 3));
        #[cfg(any(unix, windows))]
        {
            let root = bytes(&tree.0);
            let reject_line = capture_stderr(|| {
                validate(&root);
            });
            assert!(
                reject_line.starts_with(b"HP2_DATA_IDENTITY_REJECT data.hash_mismatch "),
                "stderr carries 'HP2_DATA_IDENTITY_REJECT data.hash_mismatch <detail>'"
            );
        }
        // Re-run outside capture to check the structured status too.
        let status_tree = Tree::new();
        status_tree.put("System/Default.ini", DEFAULT_INI);
        status_tree.put("Maps/Entry.unr", &corrupted);
        status_tree.put("overlay-checksums.txt", &checksums_text(&files));
        status_tree.put("overlay-manifest.json", &manifest_json(&files, "safe", 3));
        let outcome = validate(&bytes(&status_tree.0));
        expect_reason(
            &outcome,
            6,
            "data.hash_mismatch",
            "same-length corruption reports data.hash_mismatch",
        );
    }

    #[test]
    fn consistent_overlays_report_safe_full_and_retail_only_profiles() {
        let _serial = serial();
        let files = standard_files();
        let cases: &[(&str, i32, i32, &str)] = &[
            ("safe", 3, SAFE, "consistent safe overlay is accepted"),
            ("full", 2, FULL, "full overlay maps to the full profile"),
            ("retail-only", 3, RETAIL_ONLY, "retail-only overlay maps to the retail-only profile"),
        ];
        for &(profile, schema_version, expected_profile, message) in cases {
            let tree = Tree::new();
            for (p, content) in files {
                tree.put(p, content);
            }
            tree.put("overlay-checksums.txt", &checksums_text(&files));
            tree.put(
                "overlay-manifest.json",
                &manifest_json(&files, profile, schema_version),
            );
            let outcome = validate(&bytes(&tree.0));
            assert!(outcome.success, "{message}");
            assert_eq!(outcome.profile, expected_profile, "{message}");
            assert_eq!(outcome.verified_retail.is_some(), profile == "retail-only");
            if profile == "safe" {
                assert_eq!(outcome.reason, 0, "accepted overlay has no rejection reason code");
                assert_eq!(REASONS[outcome.reason], b"");
            }
        }
    }

    #[test]
    fn prepare_paths_accepts_an_explicit_legacy_data_root() {
        let _serial = serial();
        let tree = Tree::new();
        tree.put("legacy/System/Default.ini", b"[Engine.Engine]\n");
        tree.put("Home/.keep", b"");
        let environment = ProcessEnvironment::new();
        ProcessEnvironment::set_home(&tree.0.join("Home"));
        let mut argument = b"-datadir=".to_vec();
        argument.extend_from_slice(&bytes(&tree.0.join("legacy")));
        let args: [&[u8]; 2] = [b"hp2-data-identity-tests", &argument];
        let outcome = run(0, b"", b"", &args, |_, _| 1);
        drop(environment);
        assert!(
            outcome.success,
            "PrepareHP2Paths accepts an explicit legacy data root"
        );
    }

    #[test]
    fn prepare_paths_discovers_a_retail_overlay_from_the_working_directory() {
        let _serial = serial();
        let tree = Tree::new();
        let files = standard_files();
        for (p, content) in files {
            tree.put(&format!("out/retail-data/{p}"), content);
        }
        tree.put("out/retail-data/overlay-checksums.txt", &checksums_text(&files));
        tree.put(
            "out/retail-data/overlay-manifest.json",
            &manifest_json(&files, "retail-only", 3),
        );
        tree.put("Home/.keep", b"");
        let environment = ProcessEnvironment::new();
        ProcessEnvironment::set_home(&tree.0.join("Home"));
        ProcessEnvironment::set_cwd(&tree.0);
        let outcome = run(0, b"", b"", &[b"hp2-data-identity-tests"], |_, _| 1);
        drop(environment);
        assert!(
            outcome.success,
            "PrepareHP2Paths discovers out/retail-data from the cwd"
        );
        assert!(outcome.verified_retail.is_some(), "startup retains the verified index");
    }

    #[test]
    fn ordinary_startup_prefers_installed_retail_over_checkout_data() {
        let _serial = serial();
        let tree = Tree::new();
        let installed = app_folder(&tree.0.join("Home")).join("Data/Retail");
        fs::create_dir_all(&installed).unwrap();
        let files = standard_files();
        for (relative, content) in files {
            let destination = installed.join(relative);
            fs::create_dir_all(destination.parent().unwrap()).unwrap();
            fs::write(destination, content).unwrap();
            tree.put(&format!("out/retail-data/{relative}"), content);
        }
        let manifest = manifest_json(&files, "retail-only", 3);
        let checksums = checksums_text(&files);
        fs::write(installed.join("overlay-manifest.json"), &manifest).unwrap();
        fs::write(installed.join("overlay-checksums.txt"), &checksums).unwrap();
        tree.put("out/retail-data/overlay-manifest.json", &manifest);
        tree.put("out/retail-data/overlay-checksums.txt", &checksums);
        tree.put("HarryPotter2/Unreal/System/Default.ini", b"[Prototype]\n");
        let environment = ProcessEnvironment::new();
        ProcessEnvironment::set_home(&tree.0.join("Home"));
        ProcessEnvironment::set_cwd(&tree.0);
        let expected_system = bytes(&fs::canonicalize(installed.join("System")).unwrap());
        let mut selected = Bytes::new();
        let outcome = run(0, b"", b"", &[b"hp2-game"], |system, _| {
            selected = cbytes(system).to_vec();
            1
        });
        drop(environment);
        assert!(outcome.success, "installed retail must boot");
        assert_eq!(selected, join(&expected_system, b""), "checkout must not override installed retail");
    }

    #[test]
    fn ordinary_startup_never_falls_back_to_prototype_or_mixed_overlays() {
        let _serial = serial();
        let tree = Tree::new();
        tree.put("HarryPotter2/Unreal/System/Default.ini", b"[Prototype]\n");
        tree.put("Home/.keep", b"");
        let environment = ProcessEnvironment::new();
        ProcessEnvironment::set_home(&tree.0.join("Home"));
        ProcessEnvironment::set_cwd(&tree.0);
        let installed = app_folder(&tree.0.join("Home")).join("Data/Retail");
        let prototype = app_folder(&tree.0.join("Home")).join("Data/Prototype/System");
        fs::create_dir_all(&prototype).unwrap();
        fs::write(prototype.join("Default.ini"), b"[Prototype]\n").unwrap();
        let files = standard_files();
        for profile in ["legacy", "safe", "full"] {
            for (relative, content) in files {
                let destination = installed.join(relative);
                fs::create_dir_all(destination.parent().unwrap()).unwrap();
                fs::write(destination, content).unwrap();
            }
            if profile != "legacy" {
                fs::write(installed.join("overlay-manifest.json"), manifest_json(&files, profile, 3)).unwrap();
                fs::write(installed.join("overlay-checksums.txt"), checksums_text(&files)).unwrap();
            }
            let mut installed_paths = false;
            let outcome = run(0, b"", b"", &[b"hp2-game"], |_, _| {
                installed_paths = true;
                1
            });
            assert!(!outcome.success, "{profile} must not boot implicitly");
            assert!(!installed_paths, "{profile} must not install non-retail paths");
        }
        drop(environment);
    }
}

#[cfg(all(test, any(unix, windows)))]
mod runtime_configuration_contracts;
