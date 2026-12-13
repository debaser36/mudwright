//! Localization as the main loop holds it (ENG-LOC, Languages; Switching language and
//! fallback; Voice clips and language packages; Hot reload; Budget): the declared languages,
//! the PO files of every active package, the localizer with the current language's table,
//! the installed voice packages, and the language and voice language settings it registers.
//!
//! A language's table is built on a worker from the PO files, read then, and replaces the
//! previous one in step 2 of the frame after it arrives, so only the current and the default
//! language's messages stay in memory.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use mudwright_content::{
    ContentStore, DefaultMessages, ENGINE_ROOT, GAME_ROOT, KindRegistry, Language, LanguageRules,
    LanguageTable, Localizer, MessageFormatter, NoValues, PoSource, SourceWatcher, Values,
    VoiceChoice, check_po_files, declared_languages, entry_texts, first_start_language, po_path,
    same_tag, voice_language,
};
use mudwright_core::{JobClass, JobHandle, WorkerPool};
use mudwright_screens::{SCREEN_TEXTS, SettingDef, SettingValue, Settings, SettingsError, Texts};
use mudwright_world::VoiceOver;

use crate::content::POLL_INTERVAL;
use crate::exit::EXIT_TEXTS;
use crate::player_settings::{SETTINGS_TEXTS, SettingTargets};
use crate::runner::DEVELOPMENT;
use crate::startup::STARTUP_TEXTS;

/// The language setting: a declared language's tag.
pub const LANGUAGE: &str = "localization.language";
/// The voice language setting: [`SAME_AS_TEXT`] or a declared language's tag.
pub const VOICE_LANGUAGE: &str = "localization.voice_language";
/// The voice language setting's choice "same as text".
pub const SAME_AS_TEXT: &str = "same_as_text";

/// Adds the `engine` root's English messages, the startup messages, those of the engine's
/// screens, those of the settings the facade registers, and those of Exit's reports, to
/// `defaults` (ENG-LOC, Text keys).
pub fn add_engine_messages(defaults: &mut DefaultMessages) {
    for &(key, text) in STARTUP_TEXTS
        .iter()
        .chain(SCREEN_TEXTS)
        .chain(SETTINGS_TEXTS)
        .chain(EXIT_TEXTS)
    {
        // The engine's own messages parse; its tests check each.
        if let Err(e) = defaults.insert(ENGINE_ROOT, key, text) {
            log::error!("the engine message `{key}` is invalid: {e:?}");
        }
    }
}

/// What screens show when the views bring no texts, as in tests that run frames without the
/// main loop's [`Localization`]: the `engine` root's English messages, and the keys of the
/// active content's texts.
#[derive(Debug)]
pub struct EngineTexts(RefCell<Localizer>);

impl EngineTexts {
    /// The `engine` root's English messages.
    pub fn new() -> Self {
        let mut defaults = DefaultMessages::new();
        add_engine_messages(&mut defaults);
        let formatter = MessageFormatter::new(LanguageRules::new("en"));
        Self(RefCell::new(Localizer::new(defaults, formatter, false)))
    }
}

impl Default for EngineTexts {
    fn default() -> Self {
        Self::new()
    }
}

impl Texts for EngineTexts {
    fn format(&self, engine: bool, key: &str, passed: &dyn Values, out: &mut String) {
        if engine {
            let mut localizer = self.0.borrow_mut();
            localizer.format_into(ENGINE_ROOT, key, passed, &NoValues, out);
        } else {
            out.push_str(key);
        }
    }

    fn engine_has(&self, key: &str) -> bool {
        self.0.borrow().defaults().get(ENGINE_ROOT, key).is_some()
    }
}

/// A PO file of an active package, in load order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LangFile {
    /// Its logical path, `lang/<language tag>/<root name>.po`.
    pub path: String,
    /// Whether it is in the game's own files.
    pub own: bool,
}

type Read = dyn Fn(&str) -> Result<String, String> + Send + Sync;

/// The PO files of every active package, in load order, and how to read one by its logical
/// path. A file is read on a worker when its language's table is built, so the text of
/// languages not shown isn't held.
#[derive(Clone)]
pub struct LangFiles {
    list: Vec<LangFile>,
    read: Arc<Read>,
}

impl fmt::Debug for LangFiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LangFiles")
            .field("list", &self.list)
            .finish_non_exhaustive()
    }
}

impl LangFiles {
    /// The files `list`, read by `read`.
    pub fn new(
        list: Vec<LangFile>,
        read: impl Fn(&str) -> Result<String, String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            list,
            read: Arc::new(read),
        }
    }

    /// No files.
    pub fn none() -> Self {
        Self::new(Vec::new(), |path| Err(format!("there is no file `{path}`")))
    }

    /// Files whose text is held in memory, for tests and tools.
    pub fn in_memory(files: Vec<(LangFile, String)>) -> Self {
        let (list, texts): (Vec<LangFile>, Vec<String>) = files.into_iter().unzip();
        let texts: HashMap<String, String> =
            list.iter().map(|f| f.path.clone()).zip(texts).collect();
        Self::new(list, move |path| {
            texts
                .get(path)
                .cloned()
                .ok_or_else(|| format!("there is no file `{path}`"))
        })
    }

    /// The PO files under a content root's `lang` directory, read from disk: a development
    /// build's sources. `own` says whether the root is the game's.
    pub fn under(root: &Path, own: bool) -> Self {
        let mut list = Vec::new();
        let mut stack = vec![root.join("lang")];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().is_some_and(|e| e == "po") {
                    let name = path.strip_prefix(root).unwrap_or(&path);
                    let path = name.to_string_lossy().replace('\\', "/");
                    list.push(LangFile { path, own });
                }
            }
        }
        list.sort_by(|a, b| a.path.cmp(&b.path));
        let root: PathBuf = root.to_path_buf();
        Self::new(list, move |path| {
            std::fs::read_to_string(root.join(path)).map_err(|e| e.to_string())
        })
    }

    /// The files, in load order.
    pub fn list(&self) -> &[LangFile] {
        &self.list
    }
}

/// One language's messages in memory, as the memory report shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableMemory {
    /// The language's tag.
    pub tag: String,
    /// The bytes its messages hold.
    pub bytes: usize,
}

/// Tables built on workers and applied in step 2, by the number of the switch they serve.
type Arrived = Rc<RefCell<Vec<(u64, LanguageTable)>>>;

/// Watches a development build's PO files.
#[derive(Debug)]
struct Watch {
    watcher: SourceWatcher,
    own: bool,
    last_poll: Option<Instant>,
}

/// The languages, translations, and voice packages of the active content.
#[derive(Debug)]
pub struct Localization {
    default: String,
    languages: Vec<Language>,
    files: LangFiles,
    globals: Arc<Vec<String>>,
    localizer: Localizer,
    voices: Vec<String>,
    voice: VoiceChoice,
    /// The voice language last given to the voice-over, `None` before the first time.
    carried: Option<Option<String>>,
    /// The language last chosen, shown once its table arrives.
    target: String,
    /// The number of the latest switch or reload.
    switch: u64,
    /// The job building the target's table, if one is in flight.
    loading: Option<JobHandle>,
    arrived: Arrived,
    watch: Option<Watch>,
}

impl Localization {
    /// Shows the default language `default`. `languages` are the declared languages in
    /// declaration order; the default language comes first even if no entry declares it.
    /// Of `files`, those for undeclared languages or at other paths are skipped with one
    /// warning each. `voices` are the declared languages whose voice package is installed,
    /// in declaration order.
    pub fn new(
        default: &str,
        mut languages: Vec<Language>,
        defaults: DefaultMessages,
        files: LangFiles,
        voices: Vec<String>,
        development: bool,
    ) -> Self {
        match languages.iter().position(|l| same_tag(&l.tag, default)) {
            Some(i) => {
                let first = languages.remove(i);
                languages.insert(0, first);
            }
            None => languages.insert(
                0,
                Language {
                    tag: default.to_owned(),
                    name: default.to_owned(),
                },
            ),
        }
        let declared: Vec<&str> = languages.iter().map(|l| l.tag.as_str()).collect();
        check_po_files(&paths(&files.list), &declared);
        let formatter = MessageFormatter::new(LanguageRules::new(&languages[0].tag));
        Self {
            default: languages[0].tag.clone(),
            target: languages[0].tag.clone(),
            localizer: Localizer::new(defaults, formatter, development),
            languages,
            files,
            globals: Arc::default(),
            voices,
            voice: VoiceChoice::SameAsText,
            carried: None,
            switch: 0,
            loading: None,
            arrived: Rc::default(),
            watch: None,
        }
    }

    /// The same, with the message globals translations may read.
    pub fn with_globals(mut self, globals: &[&str]) -> Self {
        self.globals = Arc::new(globals.iter().map(|&g| g.to_owned()).collect());
        self
    }

    /// The same, watching the PO files under a content root, for a development build's hot
    /// reload. `own` says whether the root is the game's.
    pub fn watching(mut self, root: &Path, own: bool) -> Self {
        self.watch = Some(Watch {
            watcher: SourceWatcher::with_extensions(root, &["po"]),
            own,
            last_poll: None,
        });
        self
    }

    /// The main loop's localization: of the data content a development build loads from
    /// the sources at `root`, or of the engine's messages alone without content. The default
    /// language's messages are the `engine` root's and the active entries' texts; the PO
    /// files under the root are watched for hot reload. `voices` answers which of the
    /// declared tags it is given have their voice package installed.
    pub fn for_content(
        default: &str,
        content: Option<(&ContentStore, &KindRegistry, &Path)>,
        globals: &[&str],
        voices: impl FnOnce(&[&str]) -> Vec<String>,
    ) -> Self {
        let mut defaults = DefaultMessages::new();
        add_engine_messages(&mut defaults);
        let Some((store, kinds, root)) = content else {
            let voices = voices(&[default]);
            let files = LangFiles::none();
            return Self::new(default, Vec::new(), defaults, files, voices, DEVELOPMENT)
                .with_globals(globals);
        };
        for checked in store.entries() {
            for t in entry_texts(&checked.entry, kinds) {
                // Validation checked the syntax of every accepted entry's text.
                let _ = defaults.insert(GAME_ROOT, &t.key, &t.text);
                defaults.show_from(&t.key, vec![GAME_ROOT.to_owned()]);
            }
        }
        let languages = declared_languages(store.entries().map(|c| &c.entry), &[]);
        let tags: Vec<&str> = languages.iter().map(|l| l.tag.as_str()).collect();
        let voices = voices(&tags);
        let files = LangFiles::under(root, true);
        Self::new(default, languages, defaults, files, voices, DEVELOPMENT)
            .with_globals(globals)
            .watching(root, true)
    }

    /// Chooses the language the language setting holds, if it holds one: see
    /// [`Self::set_language`]. The voice language waits for a world session's voice-over
    /// ([`Self::carry_out`]).
    pub fn carry_out_language<C>(&mut self, targets: &SettingTargets, pool: &mut WorkerPool<C>) {
        if let Some(tag) = &targets.language {
            self.set_language(tag, pool);
        }
    }

    /// The declared languages, the default language first, then in declaration order.
    pub fn languages(&self) -> &[Language] {
        &self.languages
    }

    /// The default language's tag.
    pub fn default_language(&self) -> &str {
        &self.default
    }

    /// The language shown now.
    pub fn language(&self) -> &str {
        self.localizer.language()
    }

    /// The language last chosen, which shows once its table arrives.
    pub fn chosen_language(&self) -> &str {
        &self.target
    }

    /// Whether a language's table is being built.
    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    /// Chooses a declared language. The default language shows at once, and the previous
    /// table is freed; another language's table is built on a worker of `pool` and shows
    /// once [`Localization::apply_loaded`] takes it (ENG-LOC, Budget). A tag no language
    /// declares changes nothing, with one warning.
    pub fn set_language<C>(&mut self, tag: &str, pool: &mut WorkerPool<C>) {
        if same_tag(tag, &self.target) {
            return;
        }
        let Some(language) = self.languages.iter().find(|l| same_tag(&l.tag, tag)) else {
            log::warn!("no language entry declares `{tag}`, so the language stays as it is");
            return;
        };
        self.target = language.tag.clone();
        if same_tag(&self.target, &self.default) {
            self.switch += 1;
            if let Some(job) = self.loading.take() {
                pool.cancel(job);
            }
            self.localizer.set_language(None);
        } else {
            self.load(pool);
        }
    }

    /// Starts building the chosen language's table, replacing a build in flight.
    fn load<C>(&mut self, pool: &mut WorkerPool<C>) {
        self.switch += 1;
        if let Some(job) = self.loading.take() {
            pool.cancel(job);
        }
        let switch = self.switch;
        let tag = self.target.clone();
        let files = self.files.clone();
        let defaults = self.localizer.shared_defaults();
        let globals = Arc::clone(&self.globals);
        let arrived = Rc::clone(&self.arrived);
        let job = pool.submit_long(
            JobClass::Urgent,
            move || build_table(&tag, &files, &defaults, &globals).into_sendable(),
            move |table, _: &mut C| {
                let table = LanguageTable::from_sendable(table);
                arrived.borrow_mut().push((switch, table));
            },
        );
        self.loading = Some(job);
    }

    /// Shows the chosen language's table if it arrived, freeing the previous one: call in
    /// step 2, after the worker pool applies its results. Returns whether it changed the
    /// language's messages.
    pub fn apply_loaded(&mut self) -> bool {
        let arrived = std::mem::take(&mut *self.arrived.borrow_mut());
        let mut changed = false;
        for (switch, table) in arrived {
            if switch == self.switch && self.loading.is_some() {
                self.loading = None;
                self.localizer.set_language(Some(table));
                changed = true;
            }
        }
        changed
    }

    /// Hot reload: takes changed, added, and removed PO files of the watched root, each with
    /// its text or `None` if removed, and rebuilds the shown language's table if one of them
    /// is in it. Its files are read again, so the text passed is not used. Returns whether a
    /// rebuild started.
    pub fn reload<C>(
        &mut self,
        changed: &[(String, Option<String>)],
        own: bool,
        pool: &mut WorkerPool<C>,
    ) -> bool {
        let mut rebuild = false;
        for (path, text) in changed {
            let Some((tag, _)) = po_path(path) else {
                continue;
            };
            let known = self.files.list.iter().position(|f| &f.path == path);
            match (known, text) {
                (Some(i), None) => {
                    self.files.list.remove(i);
                }
                (None, Some(_)) => {
                    let file = LangFile {
                        path: path.clone(),
                        own,
                    };
                    let declared: Vec<&str> =
                        self.languages.iter().map(|l| l.tag.as_str()).collect();
                    check_po_files(&paths(std::slice::from_ref(&file)), &declared);
                    self.files.list.push(file);
                }
                _ => {}
            }
            rebuild |= same_tag(tag, &self.target) && !same_tag(tag, &self.default);
        }
        if rebuild {
            self.load(pool);
        }
        rebuild
    }

    /// Polls the watched root's PO files and reloads those that changed: call once per frame
    /// in a development build. Does nothing without [`Localization::watching`].
    pub fn poll<C>(&mut self, now: Instant, pool: &mut WorkerPool<C>) -> bool {
        let Some(watch) = &mut self.watch else {
            return false;
        };
        if watch.last_poll.is_some_and(|t| now < t + POLL_INTERVAL) {
            return false;
        }
        watch.last_poll = Some(now);
        let changed = watch.watcher.poll();
        let own = watch.own;
        !changed.is_empty() && self.reload(&changed, own, pool)
    }

    /// The languages whose messages are in memory, the default language first: the memory
    /// report's localization rows.
    pub fn memory(&self) -> Vec<TableMemory> {
        let mut rows = vec![TableMemory {
            tag: self.default.clone(),
            bytes: self.localizer.defaults().bytes(),
        }];
        let tables = self.localizer.table().into_iter();
        let arrived = self.arrived.borrow();
        for table in tables.chain(arrived.iter().map(|(_, t)| t)) {
            rows.push(TableMemory {
                tag: table.rules().tag().to_owned(),
                bytes: table.bytes(),
            });
        }
        rows
    }

    /// The localizer, which shows messages in the current language.
    pub fn localizer(&mut self) -> &mut Localizer {
        &mut self.localizer
    }

    /// The declared languages whose voice package is installed, in declaration order.
    pub fn installed_voices(&self) -> &[String] {
        &self.voices
    }

    /// Sets the voice language setting's choice.
    pub fn set_voice(&mut self, choice: VoiceChoice) {
        self.voice = choice;
    }

    /// The language whose clips lines play, or `None` for no clips; "same as text" follows
    /// the language last chosen.
    pub fn voice_language(&self) -> Option<String> {
        voice_language(&self.voice, &self.target, &self.voices)
    }

    /// Carries out the language and voice language settings, and gives the voice-over the
    /// voice language when it changed since the last call, or the first time; a clip
    /// already playing plays to its end, and the next line uses the new setting.
    pub fn carry_out<C>(
        &mut self,
        targets: &SettingTargets,
        voice_over: &mut VoiceOver,
        pool: &mut WorkerPool<C>,
    ) {
        if let Some(tag) = &targets.language {
            self.set_language(tag, pool);
        }
        self.voice = targets.voice.clone();
        let now = self.voice_language();
        if self.carried.as_ref() != Some(&now) {
            voice_over.set_language(now.as_deref());
            self.carried = Some(now);
        }
    }
}

/// Builds a language's table from the files for it, reading each: runs on a worker.
fn build_table(
    tag: &str,
    files: &LangFiles,
    defaults: &DefaultMessages,
    globals: &[String],
) -> LanguageTable {
    let mut texts = Vec::new();
    for file in &files.list {
        if !po_path(&file.path).is_some_and(|(t, _)| same_tag(t, tag)) {
            continue;
        }
        match (files.read)(&file.path) {
            Ok(text) => texts.push((file, text)),
            Err(e) => log::error!(
                "{}: can't be read ({e}), so none of its translations apply",
                file.path
            ),
        }
    }
    let sources: Vec<PoSource<'_>> = texts
        .iter()
        .map(|(f, text)| PoSource {
            path: &f.path,
            text,
            own: f.own,
        })
        .collect();
    let globals: Vec<&str> = globals.iter().map(String::as_str).collect();
    let (table, _) = LanguageTable::build(LanguageRules::new(tag), &sources, defaults, &globals);
    table
}

/// The files as sources without text, for the checks that need only their paths.
fn paths(files: &[LangFile]) -> Vec<PoSource<'_>> {
    files
        .iter()
        .map(|f| PoSource {
            path: &f.path,
            text: "",
            own: f.own,
        })
        .collect()
}

/// Registers the language setting, listing every declared language by its name in itself,
/// whose default, for a first start, is the first of the OS's preferred languages `os` that a
/// declared language matches, else the default language; and the voice language setting,
/// listing "same as text", its default, and each language whose voice package is installed.
pub fn register_language_settings(
    settings: &mut Settings<SettingTargets>,
    localization: &Localization,
    os: &[String],
) -> Result<(), SettingsError> {
    let tags: Vec<&str> = localization
        .languages
        .iter()
        .map(|l| l.tag.as_str())
        .collect();
    let first = first_start_language(os, &tags, &localization.default);
    let names = localization
        .languages
        .iter()
        .map(|l| (l.tag.clone(), l.name.clone()))
        .collect();
    let language = SettingDef::choice(LANGUAGE, &tags, &first).shown_as(names);
    settings.register(language, |t: &mut SettingTargets, v| {
        if let SettingValue::Choice(tag) = v {
            t.language = Some(tag.clone());
        }
    })?;
    let voices: Vec<&str> = std::iter::once(SAME_AS_TEXT)
        .chain(localization.voices.iter().map(String::as_str))
        .collect();
    let names = localization
        .voices
        .iter()
        .filter_map(|v| {
            let found = localization.languages.iter().find(|l| same_tag(&l.tag, v));
            found.map(|l| (v.clone(), l.name.clone()))
        })
        .collect();
    let voice = SettingDef::choice(VOICE_LANGUAGE, &voices, SAME_AS_TEXT).shown_as(names);
    settings.register(voice, |t: &mut SettingTargets, v| {
        t.voice = match v {
            SettingValue::Choice(c) if c != SAME_AS_TEXT => VoiceChoice::Language(c.clone()),
            _ => VoiceChoice::SameAsText,
        };
    })
}

#[cfg(test)]
mod tests;
