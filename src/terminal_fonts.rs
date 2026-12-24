use ab_glyph::Font;
use anyhow::{bail, Context, Result};
use eframe::egui::{self, FontData, FontFamily, FontId};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        mpsc::{self, Receiver, TryRecvError},
        Arc,
    },
    thread,
};

const FILE_NAME: &str = "terminal-fonts.json";
const FAMILY: &str = "codebase-terminal";
const MAX_FONT: u64 = 64 * 1024 * 1024;
const NAMES: [&str; 2] = ["codebase-primary", "codebase-fallback"];

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Choice {
    path: PathBuf,
    index: u32,
}

struct Loaded {
    choice: Choice,
    font: FontData,
}

struct InstalledFace {
    name: String,
    choice: Choice,
    monospace: bool,
}

#[derive(Default)]
struct SystemFonts {
    faces: Option<Vec<InstalledFace>>,
    scan: Option<Receiver<Vec<InstalledFace>>>,
    preview: Vec<(usize, FontData)>,
    preview_rows: Vec<usize>,
    loading_preview: Option<Receiver<Vec<(usize, FontData)>>>,
    slot: usize,
}

impl SystemFonts {
    fn poll(&mut self, ctx: &egui::Context) -> bool {
        if self.faces.is_none() && self.scan.is_none() {
            let (send, receive) = mpsc::channel();
            let repaint = ctx.clone();
            thread::spawn(move || {
                let _ = send.send(installed_faces());
                repaint.request_repaint();
            });
            self.scan = Some(receive);
        }
        if let Some(scan) = &self.scan {
            match scan.try_recv() {
                Ok(faces) => {
                    self.faces = Some(faces);
                    self.scan = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.faces = Some(Vec::new());
                    self.scan = None;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        if let Some(loading) = &self.loading_preview {
            match loading.try_recv() {
                Ok(preview) => {
                    self.preview = preview;
                    self.loading_preview = None;
                    return true;
                }
                Err(TryRecvError::Disconnected) => self.loading_preview = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        false
    }

    fn request_preview(&mut self, ctx: &egui::Context, visible: Vec<usize>) {
        if self.loading_preview.is_some() || visible == self.preview_rows {
            return;
        }
        let Some(faces) = &self.faces else { return };
        let rows: Vec<_> = visible.iter().map(|&i| (i, faces[i].choice.clone())).collect();
        self.preview_rows = visible;
        let (send, receive) = mpsc::channel();
        let repaint = ctx.clone();
        thread::spawn(move || {
            let mut budget = MAX_FONT;
            let mut preview = Vec::new();
            for (index, choice) in rows {
                let Ok(metadata) = fs::metadata(&choice.path) else { continue };
                if metadata.len() > budget {
                    continue;
                }
                if let Ok(loaded) = load(choice, false) {
                    budget = budget.saturating_sub(loaded.font.font.as_ref().as_ref().len() as u64);
                    preview.push((index, loaded.font));
                }
            }
            let _ = send.send(preview);
            repaint.request_repaint();
        });
        self.loading_preview = Some(receive);
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub struct Manager {
    pub visible: bool,
    choices: [Option<Choice>; 2],
    loaded: [Option<FontData>; 2],
    index: [u32; 2],
    pending: Option<Receiver<Result<Option<(usize, Loaded)>>>>,
    pending_owner: Option<crate::ui_dialogs::OwnerIdentity>,
    picker: Option<(
        crate::file_picker_broker::Ticket,
        crate::ui_dialogs::OwnerIdentity,
        usize,
        u32,
    )>,
    error: String,
    #[cfg_attr(not(test), allow(dead_code))]
    error_phrase: Option<(&'static str, String)>,
    system: SystemFonts,
    
}

#[cfg_attr(not(test), allow(dead_code))]
impl Manager {
    #[cfg_attr(not(test), allow(dead_code))]
    fn set_picker_error(&mut self) {
        let key = "msg.cc993a7d4be5ccd4";
        self.error = crate::i18n::text(key).to_owned();
        self.error_phrase = Some((key, self.error.clone()));
    }

    
    
    
    
    
    
    
    pub fn new(ctx: &egui::Context) -> Self {
        let (choices, mut error) = match crate::storage::load::<[Option<Choice>; 2]>(FILE_NAME) {
            Ok(choices) => (choices, String::new()),
            Err(error) => (
                [None, None],
                crate::tr_format!("msg.4cbe3868bf4ef5b3", error = error),
            ),
        };
        let mut loaded = [None, None];
        let mut index = [0, 0];
        for slot in 0..2 {
            if let Some(choice) = &choices[slot] {
                index[slot] = choice.index;
                match load(choice.clone(), slot == 0) {
                    Ok(font) => loaded[slot] = Some(font.font),
                    Err(cause) => {
                        if !error.is_empty() {
                            error.push('\n');
                        }
                        error.push_str(&format!("{}: {cause:#}", choice.path.display()));
                    }
                }
            }
        }
        let manager = Self {
            visible: false,
            choices,
            loaded,
            index,
            pending: None,
            pending_owner: None,
            picker: None,
            error,
            error_phrase: None,
            system: Default::default(),
            
        };
        manager.apply(ctx);
        manager
    }

    pub fn font(&self, size: f32) -> FontId {
        FontId::new(size, FontFamily::Name(Arc::from(FAMILY)))
    }

    fn apply(&self, ctx: &egui::Context) {
        let mut definitions = crate::ui_fonts::definitions();
        let mut family = definitions
            .families
            .get(&FontFamily::Monospace)
            .cloned()
            .unwrap_or_default();
        for (slot, font) in self.loaded.iter().enumerate() {
            if let Some(font) = font {
                let name = NAMES[slot].to_owned();
                definitions
                    .font_data
                    .insert(name.clone(), Arc::new(font.clone()));
                if slot == 0 {
                    family.insert(0, name);
                } else {
                    let index = if self.loaded[0].is_some() {
                        1
                    } else {
                        1.min(family.len())
                    };
                    family.insert(index, name);
                }
            }
        }
        definitions
            .families
            .insert(FontFamily::Name(Arc::from(FAMILY)), family);
        let fallbacks = definitions.families[&FontFamily::Proportional].clone();
        for (index, face) in &self.system.preview {
            let name = format!("system-font-preview-{index}");
            definitions
                .font_data
                .insert(name.clone(), Arc::new(face.clone()));
            let fonts = std::iter::once(name.clone()).chain(fallbacks.iter().cloned()).collect();
            definitions.families.insert(FontFamily::Name(Arc::from(name)), fonts);
        }
        ctx.set_fonts(definitions);
    }

    fn select(
        &mut self,
        ctx: &egui::Context,
        slot: usize,
        path: PathBuf,
        index: u32,
        owner: crate::ui_dialogs::OwnerIdentity,
    ) {
        if self.pending.is_some() {
            return;
        }
        let (send, receive) = mpsc::channel();
        let repaint = ctx.clone();
        let started = thread::Builder::new()
            .name("codebase-font".into())
            .spawn(move || {
                let result = load(Choice { path, index }, slot == 0).map(|font| Some((slot, font)));
                let _ = send.send(result);
                repaint.request_repaint();
            });
        match started {
            Ok(_) => {
                self.pending = Some(receive);
                self.pending_owner = Some(owner);
                self.error.clear();
            }
            Err(error) => self.error = crate::tr_format!("msg.2cd05bf1df0ca308", error = error),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn poll(&mut self, ctx: &egui::Context) {
        self.poll_in_appearance(ctx, false);
    }

    pub(crate) fn poll_in_appearance(&mut self, ctx: &egui::Context, appearance: bool) {
        if (!self.visible && !appearance)
            || self
                .pending_owner
                .is_some_and(|owner| !crate::ui_dialogs::owner_identity_live(ctx, owner))
        {
            self.picker = None;
            self.pending = None;
            self.pending_owner = None;
            return;
        }
        if let Some((ticket, owner, slot, index)) = &self.picker {
            if let Some(reply) = ticket.try_take() {
                let (owner, slot, index) = (*owner, *slot, *index);
                self.picker = None;
                if crate::ui_dialogs::owner_identity_live(ctx, owner) {
                    match reply {
                        crate::file_picker_broker::Reply::Selected(selection) => {
                            if let Some(path) = selection.paths.into_iter().next() {
                                self.select(ctx, slot, path, index, owner);
                            }
                        }
                        crate::file_picker_broker::Reply::Failed(error) => {
                            self.error = crate::tr_format!("msg.c6b9df78c0d73c03", error = error)
                        }
                        crate::file_picker_broker::Reply::Cancelled => {}
                    }
                }
            }
        }
        let Some(receive) = &self.pending else {
            return;
        };
        let result = match receive.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err(anyhow::anyhow!(crate::i18n::text("msg.e15817b4c7741a21")))
            }
        };
        self.pending = None;
        self.pending_owner = None;
        match result {
            Ok(Some((slot, loaded))) => self.update(ctx, slot, Some(loaded)),
            Ok(None) => {}
            Err(error) => self.error = format!("{error:#}"),
        }
    }

    pub(crate) fn system_settings(&mut self, ui: &mut egui::Ui) {
        use crate::i18n::text;
        if self.system.poll(ui.ctx()) {
            self.apply(ui.ctx());
        }
        ui.strong(text("msg.128190682908faf9"));
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.system.slot, 0, text("msg.3043240abf91ee85"));
            ui.selectable_value(&mut self.system.slot, 1, text("msg.273d055ab912c543"));
        });
        let slot = self.system.slot;
        let mut selected = None;
        let mut reset = false;
        let mut preview = Vec::new();
        let busy = self.pending.is_some();
        ui.add_enabled_ui(!busy, |ui| {
            reset = ui.selectable_label(self.choices[slot].is_none(), text("msg.afc25415a9955c5e")).clicked();
            if let Some(faces) = &self.system.faces {
                let choices: Vec<_> = faces.iter().enumerate()
                    .filter(|(_, face)| slot != 0 || face.monospace)
                    .collect();
                let families = ui.ctx().fonts(|fonts| fonts.families());
                let row_height = ui.spacing().interact_size.y.max(24.);
                egui::ScrollArea::vertical().id_salt(("system-terminal-fonts", slot))
                    .max_height(180.)
                    .show_rows(ui, row_height, choices.len(), |ui, range| {
                        for &(index, face) in &choices[range] {
                            preview.push(index);
                            let family = FontFamily::Name(Arc::from(format!("system-font-preview-{index}")));
                            let label = egui::RichText::new(&face.name);
                            let label = if families.contains(&family) { label.family(family) } else { label };
                            let current = self.choices[slot].as_ref() == Some(&face.choice);
                            if ui.add_sized([ui.available_width(), row_height],
                                egui::Button::new(label).selected(current).truncate()).clicked()
                            {
                                selected = Some(face.choice.clone());
                            }
                        }
                    });
            } else {
                ui.spinner();
            }
        });
        self.system.request_preview(ui.ctx(), preview);
        if reset && self.choices[slot].is_some() {
            self.update(ui.ctx(), slot, None);
        }
        if let Some(choice) = selected {
            let viewport = ui.ctx().viewport_id();
            if let Some(owner) = crate::ui_dialogs::owner_identity(ui.ctx(), viewport) {
                self.select(ui.ctx(), slot, choice.path, choice.index, owner);
            }
        }
        if busy {
            ui.spinner();
        }
        crate::ui_widgets::error_notification(ui, &self.error);
    }

    fn update(&mut self, ctx: &egui::Context, slot: usize, value: Option<Loaded>) {
        let mut choices = self.choices.clone();
        choices[slot] = value.as_ref().map(|loaded| loaded.choice.clone());
        match crate::storage::save(FILE_NAME, &choices) {
            Ok(()) => {
                self.index[slot] = choices[slot].as_ref().map_or(0, |choice| choice.index);
                self.choices = choices;
                self.loaded[slot] = value.map(|loaded| loaded.font);
                self.error.clear();
                self.apply(ctx);
            }
            Err(error) => self.error = crate::tr_format!("msg.c1cda6a95b2292b7", error = error),
        }
    }

    
    
}

fn read_font(path: &Path) -> Result<Vec<u8>> {
    let metadata = fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() > MAX_FONT {
        bail!(crate::i18n::text("msg.2594be38bd4126b9"));
    }
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_FONT + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FONT {
        bail!(crate::i18n::text("msg.b2c77144238f8646"));
    }
    Ok(bytes)
}

fn installed_faces() -> Vec<InstalledFace> {
    let mut directories = Vec::new();
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            directories.push(PathBuf::from(local).join("Microsoft/Windows/Fonts"));
        }
        if let Some(windows) = std::env::var_os("SystemRoot") {
            directories.push(PathBuf::from(windows).join("Fonts"));
        }
    }
    #[cfg(not(windows))]
    {
        if let Some(base) = directories::BaseDirs::new() {
            directories.push(base.data_local_dir().join("fonts"));
            directories.push(base.home_dir().join(".fonts"));
            #[cfg(target_os = "macos")]
            directories.push(base.home_dir().join("Library/Fonts"));
        }
        #[cfg(target_os = "macos")]
        directories.extend(["/Library/Fonts".into(), "/System/Library/Fonts".into()]);
        #[cfg(not(target_os = "macos"))]
        directories.extend(["/usr/local/share/fonts".into(), "/usr/share/fonts".into()]);
    }
    let mut faces = Vec::new();
    for directory in directories {
        scan_fonts(&directory, &mut faces, 0);
    }
    faces.sort_by_cached_key(|face| (face.name.to_lowercase(), face.monospace));
    faces.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name) && a.monospace == b.monospace);
    faces
}

fn scan_fonts(directory: &Path, faces: &mut Vec<InstalledFace>, depth: usize) {
    if depth >= 8 {
        return;
    }
    let Ok(entries) = fs::read_dir(directory) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            scan_fonts(&path, faces, depth + 1);
        } else if path.extension().and_then(|extension| extension.to_str())
            .is_some_and(|extension| ["ttf", "otf", "ttc", "otc"]
                .iter().any(|kind| kind.eq_ignore_ascii_case(extension)))
        {
            let Ok(path) = path.canonicalize() else { continue };
            if let Ok(bytes) = read_font(&path) {
                faces.extend(font_faces(&path, &bytes));
            }
        }
    }
}

fn font_faces(path: &Path, bytes: &[u8]) -> Vec<InstalledFace> {
    use ttf_parser::name_id::{FULL_NAME, TYPOGRAPHIC_FAMILY, FAMILY};
    (0..ttf_parser::fonts_in_collection(bytes).unwrap_or(1).min(256))
        .filter_map(|index| {
            let face = ttf_parser::Face::parse(bytes, index).ok()?;
            let name = [FULL_NAME, TYPOGRAPHIC_FAMILY, FAMILY].into_iter()
                .find_map(|name_id| face.names().into_iter().filter(|name| name.name_id == name_id)
                    .find_map(|name| name.to_string().filter(|name| !name.trim().is_empty())))
                .or_else(|| path.file_stem().map(|name| name.to_string_lossy().into_owned()))?;
            let advance = |ch| face.glyph_hor_advance(face.glyph_index(ch)?).filter(|&width| width > 0);
            let monospace = advance('M').is_some_and(|width|
                ['W', '0', 'i', ' '].into_iter().all(|ch| advance(ch) == Some(width)));
            Some(InstalledFace { name, choice: Choice { path: path.to_owned(), index }, monospace })
        })
        .collect()
}

fn load(mut choice: Choice, primary: bool) -> Result<Loaded> {
    choice.path =
        fs::canonicalize(&choice.path).context(crate::i18n::text("msg.4ba32ceff1a151c0"))?;
    let bytes = read_font(&choice.path)?;
    let face = ab_glyph::FontRef::try_from_slice_and_index(&bytes, choice.index)
        .map_err(|_| anyhow::anyhow!(crate::i18n::text("msg.0ea97fb56fc7bfde")))?;
    if primary {
        let ids = ['M', 'i', 'W', '0', ' '].map(|ch| face.glyph_id(ch));
        if ids.iter().any(|id| id.0 == 0) {
            bail!(crate::i18n::text("msg.ee7acc485bcdbe98"));
        }
        let width = face.h_advance_unscaled(ids[0]);
        if width <= 0.0
            || ids
                .iter()
                .any(|&id| (face.h_advance_unscaled(id) - width).abs() > 0.1)
        {
            bail!(crate::i18n::text("msg.539a67bc70448784"));
        }
    }
    let mut font = FontData::from_owned(bytes);
    font.index = choice.index;
    Ok(Loaded { choice, font })
}


