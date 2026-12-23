//! Explicit file selection is preview-only until Import. No credential
//! plugin, default file lookup or connection runs when the sheet opens.
use crate::{
    cluster_flavour,
    connections::{self as conn, KubeFile, MAX_FILES},
    connections_ui::{self as ui, FileContexts},
    workspace::State,
};
use kithscope_kube::ContextChoice;
use nsh_core::prelude::*;
use std::{collections::BTreeSet, path::PathBuf};

#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ImportContext {
    pub id: u32,
    pub file: String,
    pub context: String,
    pub credential: String,
    pub badge: String,
    pub tint: String,
    pub present: bool,
    pub hidden: bool,
}
#[derive(Clone, Debug, Default, PartialEq, JsObject)]
pub struct ImportView {
    pub revision: u32,
    pub reading: bool,
    pub rows: Vec<ImportContext>,
    pub errors: Vec<String>,
}

type Files = Vec<(String, Vec<ContextChoice>)>;
#[derive(Clone, Copy)]
pub(crate) struct Controller {
    pub view: Signal<Option<ImportView>>,
    pending: Stored<Files>,
}
impl Controller {
    pub fn new() -> Self {
        Self {
            view: signal(None),
            pending: stored(vec![]),
        }
    }
    pub fn cancel(self) {
        self.view.set(None);
        self.pending.replace(vec![]);
    }
}

fn inspect(paths: Vec<String>) -> (Files, Vec<String>) {
    let mut files = vec![];
    let mut errors = vec![];
    let mut total = 0;
    if paths.len() > MAX_FILES {
        return (files, vec![format!("Choose at most {MAX_FILES} files.")]);
    }
    for path in paths {
        if path.is_empty()
            || path.len() > 4096
            || path.starts_with("cloud:")
            || files.iter().any(|(p, _)| p == &path)
        {
            continue;
        }
        match kithscope_kube::discover_contexts(PathBuf::from(&path)) {
            Ok(choices) if choices.is_empty() => {
                errors.push(format!("{} has no contexts.", ui::file_label(&path)))
            }
            Ok(choices) => {
                total += choices.len();
                if total > 1024 {
                    errors.push("More than 1,024 contexts. Import fewer files at once.".into());
                    break;
                }
                files.push((path, choices));
            }
            Err(e) => errors.push(format!("{} · {}", ui::file_label(&path), e.message)),
        }
    }
    (files, errors)
}
pub(crate) fn preview(c: State, paths: Vec<String>) {
    let intent = conn::cancel_connect(c);
    c.connection_message.set(String::new());
    c.import.view.set(Some(ImportView {
        revision: intent as u32,
        reading: true,
        ..Default::default()
    }));
    c.owner.run(|| {
        spawn(async move {
            let result = conn::background(move || inspect(paths)).await;
            if c.connect_intent.get() != intent {
                return;
            }
            let (files, errors) = result.unwrap_or_else(|e| (vec![], vec![e]));
            let mut rows = vec![];
            c.connections.with_untracked(|catalog| {
                for (path, choices) in &files {
                    let existing = catalog.files.iter().find(|file| file.path == *path);
                    for choice in choices {
                        let flavour = cluster_flavour::detect(choice);
                        let hidden = existing.is_some_and(|f| f.hidden.contains(&choice.name));
                        rows.push(ImportContext {
                            id: rows.len() as u32 + 1,
                            file: ui::file_label(path),
                            context: choice.name.clone(),
                            credential: choice
                                .exec
                                .as_ref()
                                .map(|exec| format!("Exec plugin · {exec}"))
                                .unwrap_or_else(|| choice.credential.unwrap_or("No user").into()),
                            badge: flavour.map_or("", |f| f.badge).into(),
                            tint: flavour.map_or("", |f| f.key).into(),
                            present: existing.is_some() && !hidden,
                            hidden,
                        });
                    }
                }
            });
            c.import.pending.replace(files);
            c.import.view.set(Some(ImportView {
                revision: intent as u32,
                rows,
                errors,
                reading: false,
            }));
        })
    });
}

pub(crate) fn accept(c: State, revision: u32, ids: &str) {
    if c.connect_intent.get() as u32 != revision || ids.len() > 16 * 1024 {
        return;
    }
    let Ok(ids) = serde_json::from_str::<BTreeSet<u32>>(ids) else {
        return;
    };
    let Some(view) = c.import.view.get_untracked() else {
        return;
    };
    if view.reading
        || view.revision != revision
        || ids.is_empty()
        || !ids
            .iter()
            .all(|id| view.rows.iter().any(|row| !row.present && row.id == *id))
    {
        return;
    }
    let files = c.import.pending.get();
    // Preview IDs are local to one revision. Cancelling arbitrarily many
    // imports must not grow the workspace's permanent context ID table.
    let mut row = 0u32;
    let mut catalog = c.connections.get_untracked();
    let mut updates = vec![];
    for (path, choices) in files {
        let chosen: BTreeSet<&str> = choices
            .iter()
            .filter_map(|ctx| {
                row += 1;
                ids.contains(&row).then_some(ctx.name.as_str())
            })
            .collect();
        if chosen.is_empty() {
            continue;
        }
        if let Some(entry) = catalog.files.iter_mut().find(|file| file.path == path) {
            entry.hidden.retain(|name| !chosen.contains(name.as_str()));
        } else {
            if catalog.files.len() >= MAX_FILES {
                c.import.view.update(|view| {
                    if let Some(view) = view {
                        view.errors = vec![format!(
                            "At most {MAX_FILES} kubeconfig files. Remove a file first."
                        )];
                    }
                });
                return;
            }
            let hidden = choices
                .iter()
                .filter(|ctx| !chosen.contains(ctx.name.as_str()))
                .map(|ctx| ctx.name.clone())
                .collect();
            catalog.files.push(KubeFile {
                path: path.clone(),
                hidden,
            });
        }
        updates.push((
            path,
            FileContexts {
                contexts: choices,
                read: true,
                ..Default::default()
            },
        ));
    }
    c.kubeconfigs.update(|read| read.extend(updates));
    c.connections.set(catalog);
    c.import.cancel();
    conn::persist(c);
}

#[derive(Clone, Debug, PartialEq, Props)]
pub struct KubeconfigDropProps {
    /// Library content. Dropped bytes stay on the native side.
    pub children: Prop<Children>,
    /// Suspend file drops while another dialog owns input.
    pub covered: Prop<Option<bool>>,
}
#[derive(Clone, Debug, PartialEq, Event)]
pub enum KubeconfigDropEvent {
    /// A local file is hovering over the cluster library.
    Hover(bool),
}
/// A desktop file drop target for an explicit kubeconfig preview.
#[component]
pub fn KubeconfigDrop(
    props: KubeconfigDropProps,
    cx: Scope<KubeconfigDropEvent>,
) -> impl IntoElement {
    let c = use_context::<State>().expect("workspace");
    view()
        .flex_1()
        .min_h(px(0.))
        .on_file_drag_enter(move |event: &nsh_core::element::FileDragEvent| {
            cx.emit(KubeconfigDropEvent::Hover(
                !props.covered.get_untracked().unwrap_or(false) && !event.uris.is_empty(),
            ))
        })
        .on_file_drag_leave(move || cx.emit(KubeconfigDropEvent::Hover(false)))
        .on_file_drop(move |event: &nsh_core::element::FileDropEvent| {
            cx.emit(KubeconfigDropEvent::Hover(false));
            if props.covered.get_untracked().unwrap_or(false)
                || !c.connections_open.get_untracked()
                || c.cloud.view.get_untracked().is_some()
                || c.auth_review.get_untracked().is_some()
            {
                return;
            }
            let paths = event
                .uris
                .iter()
                .take(MAX_FILES + 1)
                .filter_map(|uri| nsh_core::access::file_url_path(uri))
                .filter_map(|p| p.to_str().map(str::to_owned))
                .collect::<Vec<_>>();
            if paths.is_empty() {
                c.connection_message
                    .set("Choose a local kubeconfig file.".into());
                return;
            }
            preview(c, paths);
        })
        .child(props.children)
}
