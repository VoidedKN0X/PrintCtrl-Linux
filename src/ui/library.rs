// SPDX-License-Identifier: GPL-3.0-only
//! Bambuddy's file library (LibraryScreen.kt, LibraryManage.kt, LibraryTrashScreen.kt): browse folders,
//! pick a file to print, upload one from the phone, and keep it tidy (folders, renaming, moving, model
//! links, the trash). Changes need "Manage Library" on the API key.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::api::bambuddy::LibraryFile;
use crate::api::more::{LibraryFolder, flatten_tree};
use crate::api::{self, ApiError};
use crate::data::servers::Kind;
use crate::fmt;
use crate::i18n::{f, p, t};
use crate::rt;
use crate::ui::widgets::{self, Group};
use crate::ui::window::Window;

fn manage_message(e: ApiError) -> String {
    crate::ui::util::needs_permission(&anyhow::Error::new(e), t("Manage Library"))
}

/// Opens a web link in the browser (only http and https).
pub fn open_web_link(win: &Window, link: &str) {
    let l = link.trim();
    let lower = l.to_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        win.toast(t("That isn't a web link"));
        return;
    }
    widgets::open_url(win, l);
}

/// Sets, changes or clears (empty) your own link for where a model came from.
pub fn link_dialog(win: &Window, current: &str, permission: &'static str, save: Rc<dyn Fn(String) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), ApiError>> + Send>>>, on_saved: Rc<dyn Fn()>) {
    let d = adw::AlertDialog::new(Some(t("Your link")), Some(t("A link to where the model came from, such as its page on Printables. Leave it empty to clear it.")));
    let entry = adw::EntryRow::builder().title(t("Link")).text(current).build();
    crate::ui::hint::fits(&entry);
    entry.set_input_purpose(gtk::InputPurpose::Url);
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    list.append(&entry);
    let b = gtk::Box::new(gtk::Orientation::Vertical, 8);
    b.append(&list);
    let error = widgets::text("", &["error-text", "caption"]);
    error.set_visible(false);
    b.append(&error);
    d.set_extra_child(Some(&b));
    d.add_responses(&[("cancel", t("Cancel")), ("save", t("Save"))]);
    d.set_response_appearance("save", adw::ResponseAppearance::Suggested);
    d.set_close_response("cancel");
    let valid = |s: &str| {
        let s = s.trim().to_lowercase();
        s.is_empty() || s.starts_with("https://") || s.starts_with("http://")
    };
    {
        let (d2, error) = (d.clone(), error.clone());
        entry.connect_changed(move |e| {
            let ok = valid(&e.text());
            d2.set_response_enabled("save", ok);
            error.set_label(if ok { "" } else { t("A link starts with https:// or http://") });
            error.set_visible(!ok);
        });
    }
    let w = win.clone();
    d.connect_response(None, move |_, r| {
        if r != "save" {
            return;
        }
        let fut = save(entry.text().trim().to_string());
        let (w, on_saved) = (w.clone(), on_saved.clone());
        rt::spawn_local(async move {
            match rt::run(fut).await {
                Ok(()) => on_saved(),
                Err(e) => w.toast(&crate::ui::util::needs_permission(&anyhow::Error::new(e), permission)),
            }
        });
    });
    d.present(Some(win.widget()));
}

/// Where a library file came from: the page Bambuddy imported it from, and a link of your own.
fn source_dialog(win: &Window, file: &LibraryFile, on_saved: Rc<dyn Fn()>) {
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_start(12);
    body.set_margin_end(12);
    body.set_margin_bottom(18);
    body.append(&list);
    let d = widgets::sheet(t("Model source"), &body);
    if let Some(imported) = file.source_url.clone().filter(|s| !s.trim().is_empty()) {
        let w = win.clone();
        let i2 = imported.clone();
        list.append(&widgets::nav_row(t("Imported from"), Some(&imported), Some("web-browser-symbolic"), move || open_web_link(&w, &i2)));
    }
    let own = file.external_url.clone().filter(|s| !s.trim().is_empty());
    match &own {
        Some(o) => {
            let (w, o2) = (win.clone(), o.clone());
            list.append(&widgets::nav_row(t("Your link"), Some(o), Some("folder-publicshare-symbolic"), move || open_web_link(&w, &o2)));
        }
        None => list.append(&widgets::row(t("Your link"), Some(t("No link set")), Some("folder-publicshare-symbolic"))),
    }
    let change = widgets::pill(if own.is_none() { t("Set") } else { t("Change") }, None, "", |_| {});
    change.set_halign(gtk::Align::Center);
    body.append(&change);
    let (d2, w, id, cur) = (d.clone(), win.clone(), file.id, own.unwrap_or_default());
    change.connect_clicked(move |_| {
        d2.close();
        let save: Rc<dyn Fn(String) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), ApiError>> + Send>>> = Rc::new(move |link: String| Box::pin(async move { api::bambuddy()?.set_library_link(id, &link).await.map(|_| ()) }));
        link_dialog(&w, &cur, t("Manage Library"), save, on_saved.clone());
    });
    d.present(Some(win.widget()));
}

/// Picks where to move a file: the top of the library or any folder Bambuddy may write to.
fn move_dialog(win: &Window, file: &LibraryFile, tree: &[(LibraryFolder, usize)], on: impl Fn(Option<i64>, String) + 'static) {
    let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_start(12);
    body.set_margin_end(12);
    body.set_margin_bottom(18);
    body.append(&list);
    let d = widgets::sheet(&f("Move {a0} to", &[("a0", &file.name())]), &body);
    let on = Rc::new(on);
    let root = widgets::button_row(t("Top of the library"), None, Some("go-home-symbolic"), {
        let (d, on) = (d.clone(), on.clone());
        move || {
            d.close();
            on(None, t("Top of the library").to_string());
        }
    });
    root.set_sensitive(file.folder_id.is_some());
    list.append(&root);
    for (folder, depth) in tree.iter().filter(|(f, _)| !f.external_readonly) {
        let (d, on, fid, name) = (d.clone(), on.clone(), folder.id, folder.name.clone());
        let r = widgets::button_row(&folder.name, None, Some("folder-symbolic"), move || {
            d.close();
            on(Some(fid), name.clone());
        });
        r.set_margin_start((*depth as i32 + 1) * 14);
        r.set_sensitive(Some(folder.id) != file.folder_id);
        list.append(&r);
    }
    d.present(Some(win.widget()));
}

/// The more-menu of a row, as a popover with one button per action.
fn more_menu(label: &str, actions: Vec<(&'static str, bool, Box<dyn Fn()>)>) -> gtk::MenuButton {
    let pop = gtk::Popover::new();
    let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let actions: Vec<(&'static str, bool, Rc<dyn Fn()>)> = actions.into_iter().map(|(a, b, c)| (a, b, Rc::from(c))).collect();
    for (title, danger, on) in actions {
        let b = gtk::Button::builder().label(title).css_classes(["flat", "menu-item"]).build();
        if danger {
            b.add_css_class("error-text");
        }
        if let Some(l) = b.child().and_then(|c| c.downcast::<gtk::Label>().ok()) {
            l.set_xalign(0.0);
        }
        let p2 = pop.clone();
        b.connect_clicked(move |_| {
            p2.popdown();
            on();
        });
        col.append(&b);
    }
    pop.set_child(Some(&col));
    let m = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text(label).css_classes(["flat"]).valign(gtk::Align::Center).popover(&pop).build();
    m
}

struct Lib {
    win: Window,
    folder: RefCell<Option<i64>>,
    files: RefCell<Vec<LibraryFile>>,
    tree: RefCell<Vec<(LibraryFolder, usize)>>,
    holder: gtk::Box,
    crumbs: gtk::Box,
    search: gtk::SearchEntry,
    uploading: gtk::Box,
    me: RefCell<Option<Rc<dyn Fn()>>>,
}

impl Lib {
    fn reload(self: &Rc<Self>) {
        let me = self.clone();
        widgets::clear_box(&self.holder);
        self.holder.append(&widgets::loading());
        rt::spawn_local(async move {
            let r = rt::run(async move {
                let api = api::bambuddy()?;
                // Files are shown by folder, so without the folder list the files in folders couldn't be reached.
                let folders = api.library_folders().await?;
                let mut files = api.library_files().await?;
                files.sort_by(|a, b| b.created_at.cmp(&a.created_at));
                Ok::<_, ApiError>((files, folders))
            })
            .await;
            match r {
                Ok((files, folders)) => {
                    me.files.replace(files);
                    me.tree.replace(flatten_tree(&folders, 0));
                    me.render();
                }
                Err(e) => {
                    widgets::clear_box(&me.holder);
                    let m2 = me.clone();
                    me.holder.append(&widgets::error_view(&anyhow::Error::new(e), move || m2.reload()));
                }
            }
        });
    }

    fn by_id(&self) -> HashMap<i64, LibraryFolder> {
        self.tree.borrow().iter().map(|(f, _)| (f.id, f.clone())).collect()
    }

    fn open_folder(self: &Rc<Self>, id: Option<i64>) {
        self.folder.replace(id);
        self.render();
    }

    fn act(self: &Rc<Self>, done: Option<String>, fut: impl std::future::Future<Output = Result<Option<String>, ApiError>> + Send + 'static) {
        let me = self.clone();
        rt::spawn_local(async move {
            match rt::run(fut).await {
                Ok(None) => {
                    if let Some(d) = done {
                        me.win.toast(&d);
                    }
                    me.reload();
                }
                // Bambuddy answered "success" but skipped the move.
                Ok(Some(reason)) => me.win.toast(&f("Bambuddy didn't move the file: {a0}", &[("a0", &reason)])),
                Err(e) => me.win.toast(&manage_message(e)),
            }
        });
    }

    fn render(self: &Rc<Self>) {
        widgets::clear_box(&self.holder);
        widgets::clear_box(&self.crumbs);
        let by_id = self.by_id();
        let folder = *self.folder.borrow();
        let filter = self.search.text().trim().to_lowercase();
        let searching = !filter.is_empty();
        let all = self.files.borrow().clone();
        let tree = self.tree.borrow().clone();
        if all.is_empty() && tree.is_empty() {
            self.holder.append(&widgets::empty("folder-open-symbolic", t("The library is empty"), Some(t("Upload a file with the button at the top, or send prints to Bambuddy from OrcaSlicer."))));
            return;
        }
        // Where you are: Library › Parts › Brackets. Each step opens that folder.
        if !searching && folder.is_some() {
            let mut path = vec![];
            let mut cur = folder.and_then(|id| by_id.get(&id).cloned());
            while let Some(fo) = cur {
                cur = fo.parent_id.and_then(|p| by_id.get(&p).cloned());
                path.push(fo);
            }
            path.reverse();
            let root = gtk::Button::builder().label(t("Library")).css_classes(["flat"]).build();
            let me = self.clone();
            root.connect_clicked(move |_| me.open_folder(None));
            self.crumbs.append(&root);
            for fo in path {
                self.crumbs.append(&gtk::Label::builder().label("›").css_classes(["dim-label"]).build());
                let b = gtk::Button::builder().label(&fo.name).css_classes(["flat"]).sensitive(Some(fo.id) != folder).build();
                let (me, id) = (self.clone(), fo.id);
                b.connect_clicked(move |_| me.open_folder(Some(id)));
                self.crumbs.append(&b);
            }
        }
        self.crumbs.set_visible(!searching && folder.is_some());
        let folders: Vec<LibraryFolder> = if searching { vec![] } else { tree.iter().map(|(f, _)| f.clone()).filter(|f| f.parent_id == folder).collect() };
        let files: Vec<LibraryFile> = if searching {
            all.iter().filter(|f| f.name().to_lowercase().contains(&filter) || f.filename.to_lowercase().contains(&filter)).cloned().collect()
        } else {
            all.iter().filter(|f| f.folder_id == folder).cloned().collect()
        };
        if folders.is_empty() && files.is_empty() && !searching {
            self.holder.append(&widgets::empty("folder-open-symbolic", t("Nothing in this folder"), Some(t("Upload a file, or move one here from another folder."))));
            return;
        }
        let g = Group::new(None);
        for fo in folders {
            let n = fo.file_count;
            let mut meta = vec![p("{a0} file", "{a0} files", n, &[("a0", &n)])];
            if fo.external_readonly {
                meta.push(t("Read-only folder").to_string());
            }
            let me = self.clone();
            let fid = fo.id;
            let r = widgets::nav_row(&fo.name, Some(&meta.join("  ·  ")), Some("folder-symbolic"), move || me.open_folder(Some(fid)));
            if !fo.external_readonly {
                let (me1, me2, fo1, fo2) = (self.clone(), self.clone(), fo.clone(), fo.clone());
                r.add_suffix(&more_menu(
                    &f("More for {a0}", &[("a0", &fo.name)]),
                    vec![
                        (t("Rename"), false, Box::new(move || {
                            let me = me1.clone();
                            let id = fo1.id;
                            widgets::ask_text(&me1.win, t("Rename"), None, t("Folder name"), &fo1.name, t("Save"), false, move |name| {
                                me.act(None, async move { api::bambuddy()?.rename_folder(id, &name).await.map(|_| None) });
                            });
                        })),
                        (t("Delete folder"), true, Box::new(move || {
                            let me = me2.clone();
                            let (id, parent) = (fo2.id, fo2.parent_id);
                            widgets::confirm(&me2.win, &f("Delete {a0}?", &[("a0", &fo2.name)]), Some(t("The folder is deleted from the library together with its subfolders and files. Files stored in Bambuddy are deleted too; for a folder linked to a NAS or other external storage, only the library entries go and the files stay on that storage. This can't be undone.")), t("Delete folder"), true, move || {
                                // Leave the folder first if it's the one open (or one above it).
                                let by_id = me.by_id();
                                let mut cur = *me.folder.borrow();
                                while let Some(c) = cur {
                                    if c == id {
                                        me.folder.replace(parent);
                                        break;
                                    }
                                    cur = by_id.get(&c).and_then(|f| f.parent_id);
                                }
                                me.act(None, async move { api::bambuddy()?.delete_folder(id).await.map(|_| None) });
                            });
                        })),
                    ],
                ));
            }
            g.add(&r);
        }
        let near = crate::ui::near::Near::default();
        for file in files {
            let readonly = file.folder_id.and_then(|f| by_id.get(&f)).is_some_and(|f| f.external_readonly);
            let mut meta = vec![file.file_type.to_uppercase()];
            if let Some(s) = file.print_time_seconds {
                meta.push(fmt::seconds(s));
            }
            if let Some(gr) = file.filament_used_grams {
                meta.push(fmt::grams(gr));
            }
            if !file.printable() && file.sliceable() {
                meta.push(t("Needs slicing").to_string());
            }
            // While searching, say which folder a file is in.
            if searching {
                if let Some(n) = file.folder_id.and_then(|f| by_id.get(&f)).map(|f| f.name.clone()) {
                    meta.push(n);
                }
            }
            let (w, fid) = (self.win.clone(), file.id);
            let r = widgets::nav_row(&file.name(), Some(&meta.join("  ·  ")), None, move || crate::ui::send::open(&w, fid, false));
            let (o, pic) = crate::ui::images::thumb(44, "package-x-generic-symbolic");
            if let (Some(api), Some(u)) = (api::client(Kind::Bambuddy), api::client(Kind::Bambuddy).and_then(|a| a.library_thumbnail_url(&file))) {
                let (o, pic) = (o.clone(), pic.clone());
                near.row(|| {
                    crate::ui::near::load(move || crate::ui::images::load_thumb(&api, u, "", &o, &pic));
                    r.clone()
                });
            }
            r.add_prefix(&o);
            if !readonly {
                let (m1, m2, m3, m4) = (self.clone(), self.clone(), self.clone(), self.clone());
                let (f1, f2, f3, f4) = (file.clone(), file.clone(), file.clone(), file.clone());
                r.add_suffix(&more_menu(
                    &f("More for {a0}", &[("a0", &file.name())]),
                    vec![
                        (t("Rename"), false, Box::new(move || {
                            let me = m1.clone();
                            let id = f1.id;
                            widgets::ask_text(&m1.win, t("Rename"), None, t("File name"), &f1.filename, t("Save"), false, move |name| {
                                me.act(None, async move { api::bambuddy()?.rename_library_file(id, &name).await.map(|_| None) });
                            });
                        })),
                        (t("Move"), false, Box::new(move || {
                            let me = m2.clone();
                            let tree = m2.tree.borrow().clone();
                            let id = f2.id;
                            move_dialog(&m2.win, &f2, &tree, move |target, where_| {
                                me.act(Some(f("Moved to {a0}", &[("a0", &where_)])), async move { api::bambuddy()?.move_library_file(id, target).await });
                            });
                        })),
                        (t("Model source"), false, Box::new(move || {
                            let me = m3.clone();
                            source_dialog(&m3.win, &f3, Rc::new(move || me.reload()));
                        })),
                        (t("Move to trash"), true, Box::new(move || {
                            let me = m4.clone();
                            let (id, name) = (f4.id, f4.name());
                            widgets::confirm(&m4.win, t("Move to trash"), Some(&f("{a0} goes to Bambuddy's trash, where you can restore it until it's emptied.", &[("a0", &name)])), t("Move to trash"), true, move || {
                                me.act(Some(f("{a0} moved to the trash", &[("a0", &name)])), async move { api::bambuddy()?.trash_library_file(id).await.map(|_| None) });
                            });
                        })),
                    ],
                ));
            }
            g.add(&r);
        }
        near.watch(&g.list);
        self.holder.append(&g.root);
    }

    fn upload(self: &Rc<Self>) {
        let d = gtk::FileDialog::builder().title(t("Upload")).modal(true).build();
        crate::ui::lock::expect_return();
        let me = self.clone();
        d.open(Some(self.win.widget()), gio::Cancellable::NONE, move |r| {
            let Ok(file) = r else { return };
            let Some(path) = file.path() else { return };
            let folder = *me.folder.borrow();
            me.uploading.set_visible(true);
            let me2 = me.clone();
            rt::spawn_local(async move {
                let r = upload_path(path, folder).await;
                me2.uploading.set_visible(false);
                match r {
                    // Straight on to printing it.
                    Ok(id) => {
                        me2.reload();
                        crate::ui::send::open(&me2.win, id, false);
                    }
                    Err(e) => me2.win.toast(&crate::ui::util::humanize(&e)),
                }
            });
        });
    }
}

/// Reads a file from the phone and uploads it to the library; returns its id.
pub async fn upload_path(path: std::path::PathBuf, folder: Option<i64>) -> anyhow::Result<i64> {
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| "upload.3mf".into());
    let name: String = name.chars().take(200).collect();
    rt::run(async move {
        let data = tokio::fs::read(&path).await.map_err(|_| anyhow::Error::new(crate::ui::util::Message(t("Couldn't read the file.").into())))?;
        api::bambuddy()?.upload_library(&name, data, folder).await.map_err(|e| anyhow::Error::new(crate::ui::util::Message(manage_message(e))))
    })
    .await
}

pub fn open(win: &Window) {
    let body = widgets::column();
    let search = gtk::SearchEntry::builder().placeholder_text(t("Search the library")).margin_start(20).margin_end(20).margin_top(6).margin_bottom(6).build();
    widgets::said_as(&search, t("Search the library"));
    crate::ui::hint::fits(&search);
    body.append(&search);
    let uploading = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    uploading.set_margin_start(18);
    let sp = adw::Spinner::new();
    uploading.append(&sp);
    uploading.append(&gtk::Label::new(Some(t("Uploading…"))));
    uploading.set_visible(false);
    body.append(&uploading);
    let crumbs = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    crumbs.set_margin_start(8);
    crumbs.set_visible(false);
    let crumb_scroll = gtk::ScrolledWindow::builder().vscrollbar_policy(gtk::PolicyType::Never).child(&crumbs).build();
    // (Together: a line that comes back inside a scroller that stayed got no height until the next redraw.)
    crumbs.bind_property("visible", &crumb_scroll, "visible").sync_create().build();
    body.append(&crumb_scroll);
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&holder);
    let lib = Rc::new(Lib { win: win.clone(), folder: RefCell::new(None), files: RefCell::new(vec![]), tree: RefCell::new(vec![]), holder, crumbs, search: search.clone(), uploading, me: RefCell::new(None) });
    {
        let l = lib.clone();
        search.connect_search_changed(move |_| l.render());
    }
    lib.reload();
    let (page, header) = widgets::page(t("Library"), &widgets::scroll(&body));
    let l = lib.clone();
    header.pack_end(&widgets::icon_button("user-trash-symbolic", t("Trash"), move |_| open_trash(&l.win)));
    let l = lib.clone();
    header.pack_end(&widgets::icon_button("folder-new-symbolic", t("New folder"), move |_| {
        let l2 = l.clone();
        widgets::ask_text(&l.win, t("New folder"), None, t("Folder name"), "", t("Save"), false, move |name| {
            let parent = *l2.folder.borrow();
            l2.act(None, async move { api::bambuddy()?.create_folder(&name, parent).await.map(|_| None) });
        });
    }));
    let l = lib.clone();
    header.pack_end(&widgets::icon_button("document-send-symbolic", t("Upload"), move |_| l.upload()));
    // Back goes up one folder before it leaves the library.
    {
        let l = lib.clone();
        let key = gtk::EventControllerKey::new();
        key.connect_key_pressed(move |_, k, _, _| {
            if k == gtk::gdk::Key::Escape || k == gtk::gdk::Key::BackSpace {
                let cur = *l.folder.borrow();
                if let Some(c) = cur {
                    let parent = l.by_id().get(&c).and_then(|f| f.parent_id);
                    l.open_folder(parent);
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        page.add_controller(key);
    }
    {
        let l = lib.clone();
        page.connect_showing(move |_| {
            if l.me.borrow().is_some() {
                l.reload();
            }
            l.me.replace(Some(Rc::new(|| {})));
        });
    }
    win.push(&page);
}

/// Files deleted from the library wait in Bambuddy's trash. Restore one, delete one for good, or empty it.
pub fn open_trash(win: &Window) {
    let body = widgets::column();
    let holder = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.append(&holder);
    let (page, header) = widgets::page(t("Trash"), &widgets::scroll(&body));
    let empty_btn = gtk::Button::builder().label(t("Empty trash")).css_classes(["flat", "error-text"]).visible(false).build();
    if widgets::large_text() {
        // (No room for it beside the title.)
        empty_btn.set_halign(gtk::Align::End);
        empty_btn.set_margin_end(12);
        body.prepend(&empty_btn);
    } else {
        header.pack_end(&empty_btn);
    }
    let me: Rc<RefCell<Option<Rc<dyn Fn()>>>> = Rc::new(RefCell::new(None));
    let count = Rc::new(std::cell::Cell::new(0i64));
    let load: Rc<dyn Fn()> = {
        let (w, holder, me, empty_btn, count) = (win.clone(), holder.clone(), me.clone(), empty_btn.clone(), count.clone());
        Rc::new(move || {
            widgets::clear_box(&holder);
            holder.append(&widgets::loading());
            let (w, holder, me, empty_btn, count) = (w.clone(), holder.clone(), me.clone(), empty_btn.clone(), count.clone());
            rt::spawn_local(async move {
                let r = rt::run(async move { api::bambuddy()?.library_trash().await }).await;
                widgets::clear_box(&holder);
                let reload: Rc<dyn Fn()> = {
                    let me = me.clone();
                    Rc::new(move || {
                        if let Some(l) = { let v = me.borrow().clone(); v } {
                            l();
                        }
                    })
                };
                match r {
                    Err(e) => {
                        let r2 = reload.clone();
                        let no_key = matches!(e, ApiError::NoKey);
                        holder.append(&widgets::retry_view(&manage_message(e), no_key, move || r2()));
                    }
                    Ok((items, retention)) => {
                        count.set(items.len() as i64);
                        empty_btn.set_visible(!items.is_empty());
                        if items.is_empty() {
                            holder.append(&widgets::empty("user-trash-symbolic", t("The trash is empty"), Some(t("Files you delete from the library wait here before they're gone for good."))));
                            return;
                        }
                        if retention > 0 {
                            let l = widgets::text(&f("Bambuddy deletes files for good {a0} days after they were put in the trash.", &[("a0", &retention)]), &["dim-label", "caption"]);
                            l.set_margin_start(18);
                            l.set_margin_end(18);
                            l.set_margin_top(6);
                            holder.append(&l);
                        }
                        let g = Group::new(None);
                        for it in items {
                            let mut meta = vec![fmt::bytes(it.file_size)];
                            if let Some(fo) = &it.folder_name {
                                meta.push(f("From {a0}", &[("a0", fo)]));
                            }
                            if let Some(at) = &it.auto_purge_at {
                                meta.push(f("Deleted for good on {a0}", &[("a0", &fmt::server_date(at))]));
                            }
                            let r = widgets::row(&it.filename, Some(&meta.join("  ·  ")), Some("text-x-generic-symbolic"));
                            let id = it.id;
                            let (w2, r2, name) = (w.clone(), reload.clone(), it.filename.clone());
                            let restore = widgets::flat_icon("edit-undo-symbolic", t("Restore"), move || {
                                let (w3, r3, name) = (w2.clone(), r2.clone(), name.clone());
                                rt::spawn_local(async move {
                                    match rt::run(async move { api::bambuddy()?.restore_from_trash(id).await }).await {
                                        Ok(()) => w3.toast(&f("{a0} restored", &[("a0", &name)])),
                                        Err(e) => w3.toast(&manage_message(e)),
                                    }
                                    r3();
                                });
                            });
                            restore.add_css_class("accent-text");
                            r.add_suffix(&restore);
                            let (w2, r2, name) = (w.clone(), reload.clone(), it.filename.clone());
                            let forever = widgets::flat_icon("edit-delete-symbolic", t("Delete for good"), move || {
                                let (w3, r3) = (w2.clone(), r2.clone());
                                widgets::confirm(&w2, &f("Delete {a0} for good?", &[("a0", &name)]), Some(t("The file is removed from Bambuddy's disk. This can't be undone.")), t("Delete for good"), true, move || {
                                    let (w4, r4) = (w3.clone(), r3.clone());
                                    rt::spawn_local(async move {
                                        if let Err(e) = rt::run(async move { api::bambuddy()?.delete_from_trash(id).await }).await {
                                            w4.toast(&manage_message(e));
                                        }
                                        r4();
                                    });
                                });
                            });
                            forever.add_css_class("error-text");
                            r.add_suffix(&forever);
                            g.add(&r);
                        }
                        holder.append(&g.root);
                    }
                }
            });
        })
    };
    me.replace(Some(load.clone()));
    // It holds itself: let go once the screen is closed (release.rs).
    {
        let c = me.clone();
        crate::ui::release::on_close(&holder, move || {
            c.take();
        });
    }
    {
        let (w, load, count) = (win.clone(), load.clone(), count.clone());
        empty_btn.connect_clicked(move |_| {
            let n = count.get();
            let (w2, l2) = (w.clone(), load.clone());
            widgets::confirm(&w, t("Empty the trash?"), Some(&p("{a0} file is deleted for good. This can't be undone.", "{a0} files are deleted for good. This can't be undone.", n, &[("a0", &n)])), t("Empty trash"), true, move || {
                let (w3, l3) = (w2.clone(), l2.clone());
                rt::spawn_local(async move {
                    if let Err(e) = rt::run(async move { api::bambuddy()?.empty_trash().await }).await {
                        w3.toast(&manage_message(e));
                    }
                    l3();
                });
            });
        });
    }
    load();
    win.push(&page);
}
