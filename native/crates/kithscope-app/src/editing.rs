//! One draft owns its original connection. Navigation cannot redirect a write.
use crate::presentation::{TextStyle, Typeset};
use crate::{appearance as theme, presentation::*, workspace::State};
use kithscope_kube::{
    Connection, Target,
    editing::{EditDraft, EditPreview},
};
use nsh_base::{Editor, EditorApi, EditorElement, EditorSearch, button, editor};
use nsh_core::{element::input, prelude::*};
use std::sync::Arc;

#[derive(Clone)]
struct Draft {
    name: String,
    connection: Connection,
    draft: EditDraft,
}
#[derive(Clone, Copy)]
pub struct Controller {
    pub open: Signal<bool>,
    /// One accepted-write notification, consumed by retained page owners.
    pub(crate) applied: Signal<Option<Target>>,
    busy: Signal<bool>,
    text: Signal<String>,
    message: Signal<String>,
    navigation_notice: Signal<String>,
    draft: Stored<Option<Arc<Draft>>>,
    preview: Stored<Option<EditPreview>>,
    review: Signal<bool>,
    revision: Signal<u64>,
    generation: Signal<u64>,
    retained_generation: Stored<Option<(u64, String)>>,
    validated_text: Stored<String>,
    editor_ref: ComponentRef<Editor>,
    find_ref: ElementRef,
    retained_local: Signal<String>,
    confirm_discard: Signal<bool>,
}
impl Controller {
    pub fn new() -> Self {
        Self {
            open: signal(false),
            applied: signal(None),
            busy: signal(false),
            text: signal(String::new()),
            message: signal(String::new()),
            navigation_notice: signal(String::new()),
            draft: stored(None),
            preview: stored(None),
            review: signal(false),
            revision: signal(0),
            generation: signal(0),
            retained_generation: stored(None),
            validated_text: stored(String::new()),
            editor_ref: component_ref::<Editor>(),
            find_ref: element_ref(),
            retained_local: signal(String::new()),
            confirm_discard: signal(false),
        }
    }
    pub fn dismiss(self) -> bool {
        if self.busy.get() {
            return false;
        }

        self.text.set(self.current_text());
        self.confirm_discard.set(false);
        self.open.set(false);
        true
    }
    /// Local work exists: the editor differs from its loaded base, or a
    /// retained pre-rebase copy is still kept.
    fn is_dirty(self) -> bool {
        self.revision.get();
        let base = self
            .draft
            .with(|d| d.as_ref().map(|d| d.draft.yaml.clone()));
        match base {
            Some(base) => self.current_text() != base || !self.retained_local.get().is_empty(),
            None => !self.retained_local.get().is_empty(),
        }
    }
    /// Discarding local edits is irreversible, so a dirty draft asks first.
    fn request_discard(self) {
        if self.busy.get() {
            return;
        }
        if self.is_dirty() && !self.confirm_discard.get() {
            self.confirm_discard.set(true);
            return;
        }
        self.discard();
    }
    fn discard(self) {
        self.confirm_discard.set(false);
        self.generation.update(|g| *g += 1);
        self.open.set(false);
        self.draft.replace(None);
        self.preview.replace(None);
        self.validated_text.replace(String::new());
        self.review.set(false);
        self.text.set(String::new());
        self.retained_local.set(String::new());
        self.retained_generation.replace(None);
        self.revision.update(|r| *r += 1);
    }
    /// The draft's resource while one exists; its tab stays while editing so
    /// the tab bar names the surface shown.
    pub fn kept_title(self) -> Option<String> {
        self.revision.get();
        self.draft.with(|d| {
            d.as_ref()
                .map(|d| format!("{} {}", singular(d.draft.target.kind), d.draft.target.name))
        })
    }
    /// The draft differs from its loaded base (or keeps a retained copy).
    pub fn has_local_changes(self) -> bool {
        self.is_dirty()
    }
    /// Closing a kept draft's tab: a clean draft goes at once; local changes
    /// reopen it with the discard question, so nothing is lost silently.
    pub fn close_draft(self) {
        if self.draft.with(|d| d.is_none()) {
            return;
        }
        if self.is_dirty() {
            self.open.set(true);
        }
        self.request_discard();
    }
    pub fn resume(self) {
        if self.draft.with(|d| d.is_some()) {
            self.navigation_notice
                .set("Kept draft reopened. Its validation and review are retained.".into());
            self.open.set(true);
        }
    }
    pub fn find(self) {
        self.find_ref.focus();
    }
    fn current_text(self) -> String {
        self.editor_ref
            .api::<EditorApi>()
            .map_or_else(|| self.text.get(), |editor| editor.value())
    }
    fn source_is_current(self, source: &str) -> bool {
        self.current_text() == source && self.text.with(|text| text == source)
    }
    fn edited(self, generation: u64, value: &str) {
        if value.len() > kithscope_kube::editing::MAX_EDIT_BYTES {
            self.message
                .set("Draft exceeds 1 MiB; edit rejected.".into());
            return;
        }
        if generation == self.generation.get_untracked() {
            self.confirm_discard.set(false);
            if self.review.get() {
                self.message
                    .set("Draft changed. Validate again before Apply.".into());
            }
            self.text.set(value.to_owned());
            self.revision.update(|revision| *revision += 1);
            self.preview.replace(None);
            self.validated_text.replace(String::new());
            self.review.set(false);
        } else if self.retained_generation.with(|prior| {
            prior
                .as_ref()
                .is_some_and(|(g, base)| *g == generation && value != base)
        }) {
            self.retained_local.set(value.to_owned());
            self.message.set("A queued edit was preserved in the retained local draft. The new base is unchanged.".into());
        }
    }
    pub fn begin(self, c: State, target: Target) {
        let Some(connection) = c.kube_service.with(|s| s.edit_connection(&target)) else {
            return;
        };
        self.begin_captured(c, connection, target, crate::connections::active_name(c));
    }
    pub(crate) fn begin_captured(
        self,
        c: State,
        connection: Connection,
        target: Target,
        name: String,
    ) {
        if self.busy.get() {
            return;
        }
        if self.draft.with(|d| d.is_some())
            && !self.is_dirty()
            && !self
                .draft
                .with(|d| d.as_ref().is_some_and(|d| d.draft.target == target))
        {
            self.discard();
        }
        if self.draft.with(|d| d.is_some()) {
            self.open.set(true);
            self.navigation_notice.set(if self.draft.with(|d| d.as_ref().is_some_and(|d| d.draft.target == target)) {
                "Existing draft reopened. Its validation and review are retained.".into()
            } else {
                "Another edit was not opened. This original draft is retained; discard it explicitly before editing another resource.".into()
            });
            return;
        }
        self.navigation_notice.set(String::new());
        self.open.set(true);
        self.busy.set(true);
        self.message.set("Loading immutable edit target…".into());
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let job = runtime.spawn(async move {
            let draft = connection.prepare_edit(&target).await?;
            Ok::<_, kithscope_kube::Error>(Arc::new(Draft {
                name,
                connection,
                draft,
            }))
        });
        c.owner.run(||spawn(async move {
            let result=job.await;
            self.busy.set(false);
            match result {
                Ok(Ok(draft))=>{self.text.set(draft.draft.yaml.clone());self.draft.replace(Some(draft));self.generation.update(|g|*g+=1);self.message.set("Edit desired configuration. Status and server-managed metadata are excluded. Validate to review before Apply.".into());self.revision.update(|r|*r+=1);}
                Ok(Err(e))=>self.message.set(e.to_string()),Err(_)=>self.message.set("Edit load cancelled.".into()),
            }
        }));
    }
    fn reload_base(self, c: State) {
        let Some(old) = self.draft.get() else {
            return;
        };
        if self.busy.get() {
            return;
        }
        if !self.retained_local.get().is_empty() {
            self.message.set("A prior local copy is retained. Copy or explicitly discard it before another reload; the current draft is unchanged.".into());
            return;
        }
        self.busy.set(true);
        self.message.set("Reloading from cluster…".into());
        self.review.set(false);
        self.preview.replace(None);
        let original_generation = self.generation.get();
        let old_base = old.draft.yaml.clone();
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let job = runtime.spawn(async move {
            let draft = old.connection.prepare_edit(&old.draft.target).await?;
            Ok::<_, kithscope_kube::Error>(Arc::new(Draft {
                name: old.name.clone(),
                connection: old.connection.clone(),
                draft,
            }))
        });
        c.owner.run(||spawn(async move {let result=job.await;self.busy.set(false);match result{
            Ok(Ok(next))=>{if self.is_dirty() {self.retained_local.set(self.current_text());}self.retained_generation.replace(Some((original_generation, old_base)));self.text.set(next.draft.yaml.clone());self.draft.replace(Some(next));self.generation.update(|g|*g+=1);self.revision.update(|r|*r+=1);self.message.set(if self.retained_local.get().is_empty() {"Reloaded from cluster."} else {"Fresh base loaded from the original UID. Your prior local draft is retained below for copying desired changes. Validate the new draft before Apply."}.into());}
            Ok(Err(e))=>self.message.set(e.to_string()),Err(_)=>self.message.set("Reload cancelled; original draft retained.".into()),
        }}));
    }
    fn has_draft(self) -> bool {
        self.revision.get();
        self.draft.with(|d| d.is_some())
    }
    fn validate(self, c: State) {
        let Some(draft) = self.draft.get() else {
            return;
        };
        if self.busy.get() {
            return;
        }
        self.busy.set(true);
        self.review.set(false);
        self.preview.replace(None);
        self.message
            .set("Checking UID/version and server dry-run…".into());
        let text = self.current_text();
        self.text.set(text.clone());
        let expected_text = text.clone();
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let job =
            runtime.spawn(async move { draft.connection.validate_edit(&draft.draft, &text).await });
        c.owner.run(||spawn(async move {
            let result=job.await;
            self.busy.set(false);
            match result {
                Ok(Ok(preview))=>{if !self.source_is_current(&expected_text){self.message.set("The draft changed during validation. Local edits are retained; validate again for a current review.".into());return;}self.validated_text.replace(expected_text);self.message.set(format!("Dry-run accepted · {}. Review the exact submitted YAML and the diff below. Apply rechecks the UID and version.",change_count(&preview.diff)));self.preview.replace(Some(preview));self.review.set(true);}
                Ok(Err(e))=>self.message.set(e.to_string()),Err(_)=>self.message.set("Validation cancelled; draft retained.".into()),
            }
        }));
    }
    fn apply(self, c: State) {
        if self.busy.get() || !self.review.get() {
            return;
        }
        if self.text.get() != self.validated_text.get() {
            self.preview.replace(None);
            self.review.set(false);
            self.message
                .set("The draft changed after review. Validate again before Apply.".into());
            return;
        }
        let expected_text = self.validated_text.get();
        let (Some(draft), Some(preview)) = (self.draft.get(), self.preview.get()) else {
            return;
        };
        self.busy.set(true);
        self.review.set(false);
        self.preview.replace(None);
        self.message.set(
            "Applying the reviewed update once… Do not retry until its result is known.".into(),
        );
        let runtime = c.kube_service.with(|s| s.edit_runtime());
        let job = runtime.spawn(async move {
            draft.connection.apply_edit(&preview).await?;
            let observed = draft.connection.detail(&preview.target).await;
            Ok::<_, kithscope_kube::Error>((preview.target.clone(), observed))
        });
        c.owner.run(||spawn(async move {
            let result=job.await;
            self.busy.set(false);
            match result {
                Ok(Ok((target,observed)))=>{
                    c.kube_service.with(|service|service.refresh_selected(&target));
                    self.applied.set(Some(target.clone()));
                    let detail=match observed {Ok(detail)=>detail,Err(error)=>{self.message.set(format!("The reviewed update was accepted, but its fresh result could not be observed: {} Local draft retained; inspect the original target before any retry.",error.message));return;}};
                    if self.text.get()!=expected_text{self.message.set("The reviewed change was applied and observed. Later local edits were not applied and remain in this draft; reload a fresh base before another review.".into());return;}
                    self.generation.update(|g|*g+=1);self.message.set(format!("Applied and refreshed original resource UID {}. Close to browse the refreshed result.",detail.object.metadata().uid.clone().unwrap_or_default()));self.draft.replace(None);self.validated_text.replace(String::new());self.retained_local.set(String::new());self.retained_generation.replace(None);self.text.set(detail.yaml);self.revision.update(|r|*r+=1);
                }
                Ok(Err(e))=>self.message.set(e.to_string()),Err(_)=>self.message.set("Apply outcome unknown. Draft retained. Inspect the original server resource before trying another update.".into()),
            }
        }));
    }
}
/// Keep the bounded document in Rust; presentation supplies only its Edit action.
pub fn document_toolbar(
    value: impl Fn() -> String + Copy + 'static,
    ready: impl Fn() -> bool + Copy + 'static,
    edit: impl IntoElement,
) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .gap(px(6.))
        .h(px(32.))
        .flex_shrink_0()
        .mb(px(14.))
        .child(
            text("YAML")
                .typeset(TextStyle::Caption)
                .text_color(theme::muted),
        )
        .child(
            button()
                .app_class(crate::presentation::outlined_control_class)
                .h(px(30.))
                .px(px(6.))
                .accessibility_label("Copy YAML")
                .disabled(move || !ready())
                .on_press(move || {
                    if ready() {
                        drop(nsh_core::element::set_clipboard_text(value()));
                    }
                })
                .child(
                    crate::presentation::control_content(6.)
                        .child(crate::presentation::icon("copy"))
                        .child(text("Copy").typeset(TextStyle::Caption)),
                ),
        )
        .child(view().flex_1())
        .child(
            view()
                .border_l_1()
                .border_color(theme::line)
                .pl(px(8.))
                .child(edit),
        )
}

/// The read-only YAML viewer. `height` is the document's height in points: it
/// fills its inspector or page rather than stopping after a few lines, and long
/// values wrap instead of running off the edge.
/// `find_shortcut`: whether ⌘F focuses this document's find field (only while
/// the document is the one on screen).
pub fn yaml_view(
    value: impl Fn() -> String + Copy + 'static,
    label: &'static str,
    height: impl Fn() -> f32 + Copy + 'static,
    find_shortcut: impl Fn() -> bool + Copy + 'static,
) -> impl IntoElement {
    let query = signal(String::new());
    let field = element_ref();
    effect(move || {
        if find_shortcut() {
            on_key_with(
                "mod+f",
                KeyOptions {
                    when: nsh_core::keymap::When::Auto,
                    repeat: false,
                    ..Default::default()
                },
                move |_| field.focus(),
            );
        }
    });
    view()
        .gap(px(6.))
        .min_h(move || px(height().max(320.) + 36.))
        .flex_1()
        .child(
            // NSH inputs draw nothing of their own: use the app's field look.
            input()
                .app_class(crate::presentation::field_class)
                .element_ref(&field)
                .h(px(30.))
                .label("Find in document")
                .typeset(TextStyle::Caption)
                .placeholder("Find in document")
                .value(query)
                .on_change(move |v: &str| query.set(v.chars().take(1024).collect())),
        )
        .child(
            editor()
                .flex_1()
                .min_h(move || px(height().max(320.)))
                .value(move || Some(SharedString::from(value())))
                .language("yaml")
                .read_only(true)
                .soft_wrap(true)
                // Numbered lines mark a soft-wrapped continuation by its empty gutter.
                .line_numbers(true)
                .font_size(Points(12.))
                .line_height(Points(19.))
                .accessibility_label(label)
                .search(move || Some(EditorSearch::new(query.get()))),
        )
}

fn review_document(
    value: impl Fn() -> String + Copy + 'static,
    exact: Signal<bool>,
    search: Signal<String>,
) -> EditorElement {
    editor()
        .flex_1()
        .min_h(px(0.))
        .language(move || {
            Some(SharedString::from(if exact.get() {
                "yaml"
            } else {
                "diff"
            }))
        })
        .read_only(true)
        // Exact YAML keeps its own line numbers; the diff names its line in the
        // hunk heading instead of numbering diff rows.
        .line_numbers(move || exact.get())
        .font_size(Points(12.))
        .value(move || Some(SharedString::from(value())))
        .accessibility_label("Review resource update")
        .search(move || Some(EditorSearch::new(search.get())))
}

// Explicit component fixtures never construct an accepted edit target or
// preview. Production still derives every visible identity from its locked Draft.
#[cfg(test)]
#[derive(Clone)]
pub(crate) struct LayoutIdentity(pub String);
#[cfg(test)]
impl Controller {
    pub(crate) fn layout_fixture(self, message: String, retained: String) {
        self.open.set(true);
        self.message.set(message);
        self.retained_local.set(retained);
    }
}

/// A resource's kind as a person names one of them.
/// Changed lines of a reviewed diff as Before → After pairs, for the summary
/// above the documents. Bounded; the diff itself stays exact.
pub(crate) fn change_summary(diff: &str) -> Vec<(String, String)> {
    let mut removed = Vec::new();
    let mut pairs = Vec::new();
    for line in diff.lines() {
        if line.starts_with("---") || line.starts_with("+++") {
            continue;
        }
        if let Some(old) = line.strip_prefix('-') {
            removed.push(old.trim().to_owned());
        } else if let Some(new) = line.strip_prefix('+') {
            let old = if removed.is_empty() {
                String::new()
            } else {
                removed.remove(0)
            };
            pairs.push((old, new.trim().to_owned()));
        } else {
            pairs.extend(removed.drain(..).map(|old| (old, String::new())));
        }
        if pairs.len() >= 8 {
            break;
        }
    }
    pairs.extend(removed.into_iter().map(|old| (old, String::new())));
    pairs.truncate(8);
    pairs
}

fn singular(kind: kithscope_kube::Kind) -> &'static str {
    match kind {
        kithscope_kube::Kind::Pods => "Pod",
        kithscope_kube::Kind::Deployments => "Deployment",
    }
}

pub fn panel(c: State) -> impl IntoElement {
    let e = c.edit;
    let motion = crate::surface_motion::SurfaceMotion::new(
        move || e.open.get(),
        c.settings,
        crate::presentation::motion::CONFIRM_MS,
        crate::presentation::motion::CONFIRM_TRAVEL,
    );
    #[cfg(test)]
    let fixture_identity = stored(use_context::<LayoutIdentity>());
    dynamic(move || {
        e.open.get().then(|| {
        let search=signal(String::new());let exact=signal(false);
        view().label("Resource edit workspace").bind_opacity(&motion.opacity).bind_translate_y(&motion.offset).absolute().inset_0().bg(theme::background).px(px(crate::presentation::space::GUTTER)).py(px(16.)).gap(px(10.))
            .child(view().label("Resource edit header").h(px(32.)).flex_row().items_center().gap(px(10.)).child(text(move ||if e.review.get(){"Review change"}else{"Edit resource"}).typeset(TextStyle::Display))
                .child(dynamic(move ||(e.has_local_changes()&&!e.review.get()).then(||text("Edited").label("Draft has local changes").typeset(TextStyle::Meta).text_color(theme::warning).px(px(6.)).py(px(2.)).rounded(px(4.)).bg(theme::warning_surface))))
                .child(view().flex_1())
                .child(input().app_class(crate::presentation::field_class).w(px(240.)).h(px(30.)).typeset(TextStyle::Caption).element_ref(&e.find_ref).label("Search edit YAML").placeholder("Find in document").value(search).on_change(move |v:&str|search.set(v.chars().take(1024).collect())))
                .child(button().app_class(crate::presentation::control_class).h(px(30.)).px(px(10.)).disabled(e.busy).hover(|s|s.bg(theme::hover())).on_press(move ||{if e.has_local_changes() {e.dismiss();} else {e.discard();}}).child(crate::presentation::control_content(0.).child(text(move ||if e.has_local_changes() {"Keep draft & close"} else {"Close"}).typeset(TextStyle::Body))))
                .child(dynamic(move || (e.has_local_changes()).then(|| button().app_class(crate::presentation::destructive_control_class).h(px(30.)).px(px(10.)).disabled(e.busy).accessibility_label("Discard draft").on_press(move ||e.request_discard()).child(crate::presentation::control_content(0.).child(text("Discard draft").typeset(TextStyle::Body)))))))
            .child(dynamic(move ||e.confirm_discard.get().then(||view().label("Discard confirmation").flex_row().items_center().gap(px(10.)).px(px(12.)).py(px(8.)).rounded(px(6.)).bg(theme::danger_surface)
                .child(text(move ||e.draft.with(|d|d.as_ref().map(|d|format!("Discard local changes to {} {}? They cannot be recovered.",singular(d.draft.target.kind),d.draft.target.name)).unwrap_or_default())).typeset(TextStyle::Caption).flex_1())
                .child(button().app_class(crate::presentation::control_class).h(px(28.)).px(px(10.)).on_press(move ||e.confirm_discard.set(false)).child(crate::presentation::control_content(0.).child(text("Keep editing").typeset(TextStyle::Body))))
                .child(button().app_class(crate::presentation::destructive_control_class).h(px(28.)).px(px(10.)).disabled(e.busy).accessibility_label("Confirm discard").on_press(move ||e.discard()).child(crate::presentation::control_content(0.).child(text("Discard draft").typeset(TextStyle::Body)))))))
            .child(view().label("Immutable edit target").child(caption(move ||{
                #[cfg(test)]
                if let Some(identity) = fixture_identity.with(|fixture|fixture.as_ref().map(|value|value.0.clone())) { return identity; }
                e.revision.get();e.draft.with(|d|d.as_ref().map(|d|{let connection=if *d.name==*d.connection.context{d.name.clone()}else{format!("{} · context {}",d.name,d.connection.context)};format!("{} {} · {} / {} · UID {} · version {}",singular(d.draft.target.kind),d.draft.target.name,connection,d.draft.target.namespace,d.draft.target.uid,d.draft.resource_version)}).unwrap_or_default())})))
            .child(dynamic(move ||e.review.get().then(||{
                let pairs=e.preview.with(|p|p.as_ref().map(|p|change_summary(&p.diff)).unwrap_or_default());
                let target=e.draft.with(|d|d.as_ref().map(|d|format!("Apply replaces {} {} in {} on {}. The server rechecks its UID and version.",singular(d.draft.target.kind),d.draft.target.name,d.draft.target.namespace,d.name)).unwrap_or_default());
                view().label("Review summary").gap(px(6.)).px(px(12.)).py(px(10.)).rounded(px(6.)).bg(theme::surface)
                    .child(text(target).typeset(TextStyle::BodyStrong).selectable(true))
                    .child(view().flex_row().gap(px(12.)).child(text("Before").typeset(TextStyle::Label).text_color(theme::muted).w(px(320.))).child(text("After").typeset(TextStyle::Label).text_color(theme::muted)))
                    .child(pairs.into_iter().map(|(old,new)|view().flex_row().gap(px(12.))
                        .child(text(if old.is_empty(){"(added)".to_owned()}else{old}).typeset(TextStyle::Code).text_color(theme::danger).w(px(320.)).truncate().selectable(true))
                        .child(text(if new.is_empty(){"(removed)".to_owned()}else{new}).typeset(TextStyle::Code).text_color(theme::success).flex_1().min_w(px(0.)).truncate().selectable(true))).collect::<Vec<_>>())
            })))
            .child(view().label("Edit validation notice").child(caption(move ||e.message.get())))
            .child(dynamic(move || (!e.navigation_notice.get().is_empty()).then(|| view().label("Edit navigation notice").child(caption(move || e.navigation_notice.get())))))
            .child(view().label("Resource edit document").flex_1().child(dynamic(move ||{let generation=e.generation.get();if e.review.get(){
                view().flex_1().gap(px(8.)).child(button().app_class(crate::presentation::control_class).h(px(28.)).hover(|s|s.bg(theme::hover())).on_press(move ||exact.set(!exact.get())).px(px(10.)).self_start().child(crate::presentation::control_content(0.).child(text(move ||if exact.get(){"Show diff"}else{"Show exact submitted YAML"}).typeset(TextStyle::Caption))))
                    .child(review_document(move ||e.preview.with(|p|p.as_ref().map(|p|if exact.get(){p.yaml.clone()}else{readable_diff(&p.diff)}).unwrap_or_default()),exact,search)).into_element()
            }else{editor().component_ref(&e.editor_ref).flex_1().value(move ||Some(SharedString::from(e.text.get()))).language("yaml").line_numbers(true).read_only(move ||e.busy.get()||!e.has_draft()).font_size(Points(12.)).search(move ||Some(EditorSearch::new(search.get()))).accessibility_label("Resource YAML draft").on_change(move |v:&SharedString|e.edited(generation,v.as_str())).into_element()}})))
            .child(dynamic(move ||(!e.retained_local.get().is_empty()).then(||view().label("Retained edit document").h(px(160.)).gap(px(4.)).child(view().flex_row().items_center().child(caption("Retained local draft before rebase · copy changes into the fresh base above").flex_1()).child(button().app_class(crate::presentation::control_class).h(px(26.)).px(px(8.)).on_press(move ||{e.retained_local.set(String::new());e.retained_generation.replace(None);}).child(crate::presentation::control_content(0.).child(text("Discard retained copy").typeset(TextStyle::Meta)))))
                .child(editor().flex_1().value(move ||Some(SharedString::from(e.retained_local.get()))).language("yaml").read_only(true).font_size(Points(12.)).accessibility_label("Retained local draft")))))
            .child(view().label("Resource edit actions").h(px(36.)).flex_row().items_center().gap(px(10.))
                .child(button().app_class(crate::presentation::control_class).h(px(32.)).px(px(10.)).disabled(move ||e.busy.get()||!e.has_draft()).on_press(move ||e.reload_base(c)).child(crate::presentation::control_content(0.).child(text("Reload from cluster").typeset(TextStyle::Body))))
                .child(view().flex_1())
                .child(dynamic(move || (e.review.get()).then(|| button().app_class(crate::presentation::control_class).h(px(32.)).px(px(10.)).disabled(move ||e.busy.get()||!e.review.get()).on_press(move ||{e.review.set(false);e.preview.replace(None);}).child(crate::presentation::control_content(0.).child(text("Back to draft").typeset(TextStyle::Body))))))
                .child(dynamic(move || (!e.review.get()).then(|| button().app_class(crate::presentation::primary_control_class).h(px(32.)).px(px(12.)).disabled(move ||e.busy.get()||!e.has_draft()||!e.has_local_changes()).on_press(move ||e.validate(c)).child(crate::presentation::control_content(0.).child(text("Validate & review").typeset(TextStyle::Body))))))
                .child(dynamic(move || (e.review.get()).then(|| button().app_class(crate::presentation::primary_control_class).h(px(32.)).px(px(12.)).disabled(move ||e.busy.get()||!e.review.get()).on_press(move ||e.apply(c)).child(crate::presentation::control_content(0.).child(text("Apply reviewed change").typeset(TextStyle::Body)))))))
    })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_wait::StateWait;
    use nsh_core::{Size, element::Root};
    use nsh_engine::EngineConfig;
    use nsh_testing::Headless;
    #[component]
    fn ReviewSearchHarness() -> impl IntoElement {
        let search = signal(String::new());
        let exact = signal(false);
        let count = signal(0_u32);
        let review = component_ref::<Editor>();
        let selected = signal(String::new());
        view()
            .flex_1()
            .child(
                input()
                    .h(px(28.))
                    .label("Search edit YAML")
                    .value(search)
                    .on_change(move |value: &str| search.set(value.to_owned())),
            )
            .child(
                button()
                    .h(px(28.))
                    .accessibility_label("Toggle review format")
                    .on_press(move || exact.set(!exact.get()))
                    .child(text("Toggle review format")),
            )
            .child(
                review_document(
                    move || {
                        if exact.get() {
                            "value: needle\n".into()
                        } else {
                            "- value: needle\n+ value: needle\n".into()
                        }
                    },
                    exact,
                    search,
                )
                .component_ref(&review)
                .on_search_change(move |result: &nsh_base::EditorSearchResult| {
                    count.set(result.count)
                }),
            )
            .child(
                button()
                    .h(px(28.))
                    .accessibility_label("Next review match")
                    .on_press(move || {
                        let api = review.api::<EditorApi>().expect("mounted review editor");
                        api.run(nsh_base::EditorCommand::FindNext);
                        selected.set(api.selected_text());
                    })
                    .child(text("Next review match")),
            )
            .child(text(move || format!("Review matches: {}", count.get())))
            .child(text(move || format!("Selected match: {}", selected.get())))
    }

    #[test]
    fn review_search_reaches_diff_and_exact_yaml_without_rewriting_query() {
        let mut app = Headless::start(EngineConfig {
            viewport: Size::new(px(1000.), px(700.)),
            environment: nsh_core::platform::Environment {
                os: nsh_core::platform::Os::MacOs,
                idiom: nsh_core::platform::Idiom::Desktop,
                ..Default::default()
            },
            ..EngineConfig::new(crate::test_window::root::<ReviewSearchHarness>())
        })
        .unwrap();
        app.first_render().unwrap();
        app.type_text("label:Search edit YAML", "needle").unwrap();
        app.wait_state("text:Review matches: 2").unwrap();
        app.press("label:Toggle review format").unwrap();
        // A controlled document change recomputes matches; this NSH revision
        // reports the refreshed count on query/navigation rather than value.
        app.press("label:Next review match").unwrap();
        app.wait_state("text:Review matches: 1").unwrap();
        app.wait_state("text:Selected match: needle").unwrap();
        assert_eq!(
            app.screen().input_text("label:Search edit YAML").unwrap(),
            Some("needle")
        );
        app.clear("label:Search edit YAML").unwrap();
        app.type_text("label:Search edit YAML", "absent").unwrap();
        app.wait_state("text:Review matches: 0").unwrap();
        app.press("label:Toggle review format").unwrap();
        assert_eq!(
            app.screen().input_text("label:Search edit YAML").unwrap(),
            Some("absent")
        );
    }

    /// Actual editor events plus a captured old-generation callback, without a network.
    #[component]
    fn GuardHarness() -> impl IntoElement {
        let e = Controller::new();
        e.text.set("base".into());
        let submitted = signal(String::new());
        view()
            .gap(px(5.))
            .child(dynamic(move || {
                let generation = e.generation.get();
                editor()
                    .component_ref(&e.editor_ref)
                    .h(px(200.))
                    .value(move || Some(SharedString::from(e.text.get())))
                    .accessibility_label("Guard draft")
                    .on_change(move |v: &SharedString| e.edited(generation, v.as_str()))
            }))
            .child(
                button()
                    .on_press(move || {
                        submitted.set(e.current_text());
                        e.busy.set(true);
                    })
                    .child(text("Capture validation")),
            )
            .child(
                button()
                    .on_press(move || {
                        e.busy.set(false);
                        e.review.set(e.source_is_current(&submitted.get()));
                    })
                    .child(text("Complete validation")),
            )
            .child(
                button()
                    .on_press(move || {
                        e.validated_text.replace(e.current_text());
                        e.review.set(true);
                    })
                    .child(text("Review current text")),
            )
            .child(
                button()
                    .on_press(move || {
                        e.retained_local.set(e.current_text());
                        e.retained_generation
                            .replace(Some((e.generation.get(), "base".into())));
                        e.text.set("fresh-base".into());
                        e.generation.update(|g| *g += 1);
                        e.review.set(false);
                    })
                    .child(text("Replace base")),
            )
            .child(
                button()
                    .on_press(move || e.edited(0, "late-original"))
                    .child(text("Dispatch captured old callback")),
            )
            .child(text(move || format!("Review: {}", e.review.get())))
            .child(text(move || format!("Current: {}", e.text.get())))
            .child(text(move || {
                format!("Retained: {}", e.retained_local.get())
            }))
    }
    #[test]
    fn queued_editor_commits_invalidate_reviews_and_old_generation_cannot_replace_new_base() {
        let mut app = Headless::start(EngineConfig {
            viewport: Size::new(px(900.), px(700.)),
            ..EngineConfig::new(Root::of::<GuardHarness>())
        })
        .unwrap();
        app.first_render().unwrap();
        app.press("Capture validation").unwrap();
        app.type_text("label:Guard draft", "queued").unwrap();
        app.press("Complete validation").unwrap();
        app.wait_state("text:Review: false").unwrap();
        app.press("Review current text").unwrap();
        app.wait_state("text:Review: true").unwrap();
        app.type_text("label:Guard draft", "later").unwrap();
        app.wait_state("text:Review: false").unwrap();
        app.press("Replace base").unwrap();
        app.wait_state("text:Current: fresh-base").unwrap();
        app.press("Dispatch captured old callback").unwrap();
        app.wait_state("text:Retained: late-original").unwrap();
        assert!(app.shows("Current: fresh-base"));
    }
}

/// The bounded unified diff for reading: file headers dropped and each hunk
/// heading in words ("Line 5 · 1 line removed, 1 added"). The submitted YAML
/// itself is shown exactly by "Show exact submitted YAML".
fn readable_diff(diff: &str) -> String {
    let mut out = String::with_capacity(diff.len());
    let mut lines = diff.lines().peekable();
    while let Some(line) = lines.next() {
        if line.starts_with("--- ") || line.starts_with("+++ ") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("@@ -") {
            let start = rest
                .split([',', ' '])
                .next()
                .and_then(|n| n.parse::<usize>().ok())
                .unwrap_or(1);
            let mut hunk = String::from(line);
            hunk.push('\n');
            while let Some(next) = lines.peek() {
                if next.starts_with("@@") {
                    break;
                }
                hunk.push_str(lines.next().unwrap_or_default());
                hunk.push('\n');
            }
            out.push_str(&format!("@@ Line {start} · {} @@\n", change_count(&hunk)));
            for body in hunk.lines().skip(1) {
                out.push_str(body);
                out.push('\n');
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Removed and added lines, in words, from the bounded unified diff (headers excluded).
fn change_count(diff: &str) -> String {
    let body = diff.lines().skip_while(|line| !line.starts_with("@@"));
    let (mut removed, mut added) = (0, 0);
    for line in body.skip(1) {
        if line.starts_with('-') {
            removed += 1;
        } else if line.starts_with('+') {
            added += 1;
        }
    }
    let lines = |n: usize| {
        if n == 1 {
            "1 line".to_owned()
        } else {
            format!("{n} lines")
        }
    };
    match (removed, added) {
        (0, 0) => "no line changes".into(),
        (0, a) => format!("{} added", lines(a)),
        (r, 0) => format!("{} removed", lines(r)),
        (r, a) => format!("{} removed, {} added", lines(r), a),
    }
}

#[cfg(test)]
mod change_count_tests {
    #[test]
    fn counts_removed_and_added_lines_without_headers() {
        let diff = "--- original editable configuration\n+++ submitted editable configuration\n@@ -5,1 +5,1 @@\n-    app: a\n+    app: b\n";
        assert_eq!(super::change_count(diff), "1 line removed, 1 added");
        assert_eq!(
            super::change_count("@@ -1,0 +1,2 @@\n+a\n+b\n"),
            "2 lines added"
        );
    }
}
