//! Provider management: the add/edit form, the stored-key
//! forms, removal, the two-press connection test and the
//! presentation gate its disclosure arms on, with their
//! rendering. Split out of `ai_panel.rs`; the panel keeps
//! its state.

use super::*;

use super::config::{PendingSelect, key_setup_hint};
use super::draw::{rendered_area_text, squash_ws};
use super::selectors::DropMode;

/// What the provider form is doing (A6g step 4):
/// adding a new provider, or editing the named
/// existing one (the name it was opened with —
/// the definition the confirm addresses, whatever
/// the Name field is changed to).
#[derive(Debug)]
pub(super) enum FormMode {
    Add,
    Edit { original: String },
    /// The preset setup page (follow-up 5): a
    /// preset was picked in the preset menu, and
    /// this page — preset name as title, the
    /// masked API-key row and Auth only — is
    /// confirmed BEFORE anything is created. Its
    /// confirm runs the same add chain as the
    /// custom form's, with the key typed on the
    /// page itself.
    PresetSetup,
}

/// One provider preset (A6g completion,
/// follow-up 4; Ollama added 2026-12-11 on Jojo's
/// instruction): what the preset menu offers and
/// what its setup page starts from.
#[derive(Debug, Clone, Copy)]
pub(super) struct ProviderPreset {
    /// The provider's name — also how an existing
    /// provider is recognised as this preset's.
    pub(super) name: &'static str,
    /// The preset's endpoint. For a fixed preset
    /// this IS the provider's endpoint; for a
    /// URL-editable one it is the default the
    /// setup page pre-fills. Empty only for the
    /// Custom sentinel, which is not a real preset.
    pub(super) base_url: &'static str,
    /// The authentication the setup page starts
    /// on: Stored for keyed services, None for
    /// keyless ones (Ollama has no key to enter).
    pub(super) auth: ai::AuthMethod,
    /// Whether the endpoint is the user's own to
    /// set: a local server's address is its
    /// primary input (URL first), so the setup
    /// page — and the later edit form — carry an
    /// editable Base URL row. A hosted preset's
    /// endpoint is a constant of the service and
    /// stays locked, as before.
    pub(super) url_editable: bool,
}

/// The provider presets: OpenRouter (gev's
/// built-in default, from the engine's
/// default/template), Ollama (the keyless local
/// profile), and the Custom sentinel. Every other
/// provider (Moyu, DeepSeek, …) is something the
/// user sets up themselves as a Custom provider
/// with their own endpoint; there are deliberately
/// no other presets. The preset menu lists the
/// real presets that are not already set up, plus
/// Custom; picking a preset opens a minimal setup
/// page (follow-up 5) carrying the rows its
/// profile needs — nothing is created before its
/// confirm.
pub(super) const PROVIDER_PRESETS: [ProviderPreset; 3] = [
    ProviderPreset {
        name: "OpenRouter",
        base_url: "https://openrouter.ai/api/v1",
        auth: ai::AuthMethod::Stored,
        url_editable: false,
    },
    ProviderPreset {
        name: "Ollama",
        base_url: ai::OLLAMA_BASE_URL,
        auth: ai::AuthMethod::None,
        url_editable: true,
    },
    ProviderPreset {
        name: "Custom",
        base_url: "",
        auth: ai::AuthMethod::Stored,
        url_editable: true,
    },
];

/// One focusable row of the provider form. The
/// visible set is dynamic (follow-up 4): the
/// add-Custom form shows Name → Base URL → Auth;
/// a custom provider's edit adds the stored-key
/// action rows under Stored; a PRESET provider's
/// edit shows ONLY the key rows and Auth — its
/// name and endpoint are the preset's and are
/// not editable here — except a URL-editable
/// preset (Ollama), whose Base URL row shows in
/// both its setup page and its edit. The env-name row exists
/// only under Env auth. There is no Preset row
/// (the preset is chosen in the preset menu) and
/// no Model row anywhere (models live in the
/// model dropdown).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum FormField {
    Name,
    BaseUrl,
    ApiKey,
    Auth,
    Env,
    ReplaceKey,
    DeleteKey,
}

/// The provider form's state (follow-up 4 shape,
/// follow-up 5's key row): Auth defaults to
/// Stored; a Stored provider shows NO
/// credential-id field (the management layer
/// generates the id internally) and NO env field.
/// In the ADD flows (the custom form and the
/// preset setup page) the form also carries the
/// API key itself in a masked row — the key is
/// entered on the same page as the rest of the
/// setup and stored by the confirm, through the
/// same store-with-consent helper the credential
/// form uses. (Edit forms never carry a key:
/// replacement there goes through the credential
/// form, as before.)
#[derive(Debug)]
pub(in crate::app) struct ProviderForm {
    name: String,
    base_url: String,
    pub(in crate::app) auth: ai::AuthMethod,
    api_key_env: String,
    /// The API key typed into the add flows'
    /// masked row (follow-up 5). Rendered as
    /// bullets only; never written anywhere but
    /// the credential store.
    api_key: String,
    /// The plaintext-consent prompt is armed
    /// inside this form (follow-up 5): the
    /// confirm's key store was refused for want
    /// of approval and the form is asking, in
    /// place. Only the prompt's own 'y' retries
    /// the store with approval.
    pub(in crate::app) consent_prompt: bool,
    /// The credential reference of the provider
    /// this form's confirm ALREADY created
    /// (follow-up 5): once the add has landed, a
    /// further confirm retries ONLY the key
    /// store — the provider is never re-added.
    /// `None` until the add half succeeds.
    created_credential: Option<String>,
    /// The edit target matches a preset (by name
    /// or endpoint): the minimal view — key rows
    /// + Auth only, and the confirm never touches
    /// name/base_url/model.
    preset_provider: bool,
    /// The form's preset has a user-set endpoint
    /// (the Ollama profile): the Base URL row is
    /// shown — prefilled with the preset's
    /// default on the setup page — and the
    /// confirm DOES write it. Always false for
    /// fixed-endpoint presets and custom forms.
    preset_url_editable: bool,
    /// Index into `visible_fields()`.
    field: usize,
    pub(in crate::app) cursor: usize,
    pub(in crate::app) error: Option<String>,
    mode: FormMode,
    /// The Delete-key row's two-press arm.
    key_delete_armed: bool,
}

impl ProviderForm {
    /// The rows the form currently shows, in
    /// focus order.
    pub(super) fn visible_fields(&self) -> Vec<FormField> {
        if matches!(self.mode, FormMode::PresetSetup) {
            // The preset setup page (follow-up 5):
            // the masked key row first (Stored
            // only), then Auth, then the env row
            // Auth's Env choice reveals. The preset
            // supplies the name; a URL-editable
            // preset (Ollama) also shows its Base
            // URL row FIRST — the endpoint is that
            // profile's primary input, prefilled
            // with the preset's default.
            let mut fields = Vec::new();
            if self.preset_url_editable {
                fields.push(FormField::BaseUrl);
            }
            if self.auth == ai::AuthMethod::Stored {
                fields.push(FormField::ApiKey);
            }
            fields.push(FormField::Auth);
            if self.auth == ai::AuthMethod::Env {
                fields.push(FormField::Env);
            }
            return fields;
        }
        let stored_edit = matches!(self.mode, FormMode::Edit { .. })
            && self.auth == ai::AuthMethod::Stored;
        if self.preset_provider {
            // The minimal preset edit (follow-up 4):
            // API KEY rows first, then Auth — nothing
            // else is shown because nothing else can
            // be changed here. A URL-editable preset
            // (Ollama) is the one exception: its Base
            // URL row leads, because the endpoint is
            // the user's own and must stay fixable.
            let mut fields = Vec::new();
            if self.preset_url_editable {
                fields.push(FormField::BaseUrl);
            }
            if stored_edit {
                fields.push(FormField::ReplaceKey);
                fields.push(FormField::DeleteKey);
            }
            fields.push(FormField::Auth);
            if self.auth == ai::AuthMethod::Env {
                fields.push(FormField::Env);
            }
            return fields;
        }
        // The custom flows (follow-up 5's order):
        // Name → Base URL → API key → Auth, with
        // the env row AFTER Auth when Env is the
        // method — each method's dependent row
        // sits next to the Auth row that summons
        // it. The key row exists only in an ADD
        // (an edit replaces its key through the
        // credential form instead).
        let mut fields = vec![FormField::Name, FormField::BaseUrl];
        if matches!(self.mode, FormMode::Add) && self.auth == ai::AuthMethod::Stored {
            fields.push(FormField::ApiKey);
        }
        fields.push(FormField::Auth);
        if self.auth == ai::AuthMethod::Env {
            fields.push(FormField::Env);
        }
        if stored_edit {
            fields.push(FormField::ReplaceKey);
            fields.push(FormField::DeleteKey);
        }
        fields
    }

    /// The last row that CONFIRMS the form when
    /// Enter lands on it: the last non-key-action
    /// row (Enter on a key row triggers the row
    /// instead, as before).
    pub(super) fn confirm_field(&self) -> FormField {
        self.visible_fields()
            .into_iter()
            .filter(|f| !matches!(f, FormField::ReplaceKey | FormField::DeleteKey))
            .last()
            .unwrap_or(FormField::Auth)
    }

    /// The focused row.
    pub(in crate::app) fn current_field(&self) -> FormField {
        let fields = self.visible_fields();
        fields.get(self.field).copied().unwrap_or(FormField::Name)
    }

    /// The text of a text row, when the row is one.
    pub(super) fn text(&self, field: FormField) -> Option<&str> {
        match field {
            FormField::Name => Some(&self.name),
            FormField::BaseUrl => Some(&self.base_url),
            FormField::ApiKey => Some(&self.api_key),
            FormField::Env => Some(&self.api_key_env),
            _ => None,
        }
    }

    /// Mutable text of a text row.
    pub(super) fn text_mut(&mut self, field: FormField) -> Option<&mut String> {
        match field {
            FormField::Name => Some(&mut self.name),
            FormField::BaseUrl => Some(&mut self.base_url),
            FormField::ApiKey => Some(&mut self.api_key),
            FormField::Env => Some(&mut self.api_key_env),
            _ => None,
        }
    }

    /// Whether the form's values differ from the
    /// saved definition it edits (the key-action
    /// rows act on the SAVED definition, so they
    /// refuse while an edit is unsaved). A preset
    /// provider's name/endpoint are not the form's
    /// business, so they never count as dirty —
    /// except a URL-editable preset's endpoint,
    /// which is the form's business by design.
    pub(super) fn is_dirty(&self, current: &ai::Provider) -> bool {
        (!self.preset_provider && self.name.trim() != current.name)
            || ((!self.preset_provider || self.preset_url_editable)
                && self.base_url.trim().trim_end_matches('/') != current.base_url)
            || self.auth != current.auth
            || (self.auth == ai::AuthMethod::Env
                && self.api_key_env.trim() != current.api_key_env)
    }
}

/// The outcome of one store attempt through
/// the shared store-with-consent helper
/// (follow-up 5): the key landed (its notices
/// already emitted), the store is waiting on
/// explicit plaintext consent, or it failed with
/// the wording the calling surface should
/// present.
pub(super) enum StoreAttempt {
    Stored,
    ConsentNeeded,
    Failed(String),
}

/// Whether a recorded disclosure presentation
/// authorizes confirming the operation on
/// `name` NOW (C3.1 E3): the presentation must
/// name this target and the terminal size
/// currently in effect — a resize since the
/// presenting draw (including one not yet
/// followed by any draw) leaves the recorded
/// size stale and authorizes nothing. There is
/// NO unknown-size exception (C3.1 E4 removed
/// it): a wholly unknown size (`term_size`
/// never seeded — reachable in production
/// through a 0x0-winsize pty) has no presentation
/// to check, so it fails closed like every other
/// unpresented state. Tests that confirm an
/// armed operation establish a real presentation
/// (seed the size, draw) instead of relying on
/// a production bypass kept for their
/// convenience.
pub(super) fn presentation_authorizes(
    shown: &Option<(String, u16, u16)>,
    name: &str,
    term_size: (u16, u16),
) -> bool {
    matches!(shown, Some((n, w, h)) if n == name && (*w, *h) == term_size)
}

/// The ESSENTIAL part of the connection-test
/// arm line as the suggestion area and the
/// switcher dropdown pin it (C3.1 E2 blocker):
/// the required action first, then the charge
/// clause — the supplementary explanation
/// (`test_arm_pinned`) comes after, so wrapping
/// and row-capping can only ever cut the
/// explanation, never the action or the charge
/// wording. This is exactly the text a draw
/// must present, whole, to authorize the
/// second Ctrl+T (C3.1 E3: presentation-based
/// authorization, recorded by
/// `note_disclosure_presentations`).
pub(super) fn test_arm_essential(key: &str, name: &str) -> String {
    format!(" press {key} again to test {name} — can incur a provider charge")
}

/// The pinned connection-test arm line in full:
/// the essential action + charge clause, then
/// the supplementary explanation.
pub(super) fn test_arm_pinned(key: &str, name: &str) -> String {
    format!(
        "{}: it sends one minimal chat request",
        test_arm_essential(key, name)
    )
}

/// matches a real preset (the Custom entry,
/// whose endpoint is empty, never matches).
/// Preset providers get the preset menu's
/// set-up check and the minimal edit view.
pub(super) fn provider_matches_preset(p: &ai::Provider) -> bool {
    preset_for_provider(p).is_some()
}

/// The preset a provider matches, if any (by
/// name or endpoint; the Custom sentinel, whose
/// endpoint is empty, never matches).
pub(super) fn preset_for_provider(p: &ai::Provider) -> Option<&'static ProviderPreset> {
    PROVIDER_PRESETS.iter().find(|preset| {
        !preset.base_url.is_empty()
            && (p.name == preset.name
                || p.base_url.trim_end_matches('/') == preset.base_url.trim_end_matches('/'))
    })
}

/// Whether the preset a provider matches lets
/// the user set its endpoint (the Ollama
/// profile): its edit form carries the Base URL
/// row and its confirm writes the field.
pub(super) fn preset_url_editable(p: &ai::Provider) -> bool {
    preset_for_provider(p).is_some_and(|preset| preset.url_editable)
}

/// The stored-credential form's state (A6g
/// step 3): the provider and credential
/// reference it acts on, the masked key entry
/// (chars, with a char-index cursor), whether
/// the plaintext-consent prompt is armed (the
/// setup flow refused for want of approval and
/// the form is asking, explicitly), and an
/// error to show. Consent is never inferred:
/// the prompt is a separate keypress, and only
/// it retries the save with approval.
#[derive(Debug)]
pub(in crate::app) struct CredentialForm {
    provider: String,
    pub(in crate::app) credential: String,
    key: String,
    cursor: usize,
    pub(in crate::app) consent_prompt: bool,
    pub(in crate::app) error: Option<String>,
    /// Opened by the provider-driven setup flow
    /// (A6g completion: a provider was selected or
    /// saved with its credential absent), as
    /// opposed to an explicit key-management open
    /// (the edit form's key rows). A
    /// successful store in setup flow reopens the
    /// switcher on the discovered models; a cancel
    /// announces the provider is left
    /// unauthenticated.
    pub(in crate::app) setup_flow: bool,
}

impl Model {
    /// Open the add-CUSTOM form (the preset menu's
    /// "Custom…" row, by Enter or by click;
    /// follow-up 4): Name + Base URL + Auth only —
    /// Custom was already chosen in the menu, and
    /// the model is picked later in the model
    /// dropdown. Stored auth by default.
    pub(super) fn ai_open_add_form(&mut self) {
        self.ai.dropdown = None;
        self.ai.form = Some(ProviderForm {
            name: String::new(),
            base_url: String::new(),
            auth: ai::AuthMethod::Stored,
            api_key_env: String::new(),
            api_key: String::new(),
            consent_prompt: false,
            created_credential: None,
            preset_provider: false,
            preset_url_editable: false,
            field: 0,
            cursor: 0,
            error: None,
            mode: FormMode::Add,
            key_delete_armed: false,
        });
    }

    /// Open the preset SETUP PAGE (the preset
    /// menu's preset row; follow-up 4's pick,
    /// follow-up 5's page): the preset supplies
    /// the name and the starting authentication,
    /// and the page carries the rows its profile
    /// needs — the masked API-key row and Auth,
    /// plus an editable Base URL row for a preset
    /// whose endpoint is the user's own (Ollama).
    /// The key is entered on the same page as the
    /// rest of the setup. NOTHING is created
    /// before the page's confirm (Esc leaves no
    /// provider behind); the confirm runs the
    /// shared add chain (`ai_form_confirm_add`),
    /// key store included.
    pub(super) fn ai_add_preset(&mut self, preset: usize) {
        let Some(preset) = PROVIDER_PRESETS.get(preset) else {
            return;
        };
        let (name, url, auth, url_editable) = (
            preset.name.to_string(),
            preset.base_url.to_string(),
            preset.auth,
            preset.url_editable,
        );
        self.ai.dropdown = None;
        self.ai.form = Some(ProviderForm {
            name,
            base_url: url,
            auth,
            api_key_env: String::new(),
            api_key: String::new(),
            consent_prompt: false,
            created_credential: None,
            preset_provider: true,
            preset_url_editable: url_editable,
            field: 0,
            cursor: 0,
            error: None,
            mode: FormMode::PresetSetup,
            key_delete_armed: false,
        });
    }

    /// A plain click on a provider-form row
    /// (follow-up 3): focus the row. A text row
    /// takes the text cursor from the click column
    /// (the value starts at a fixed offset — the
    /// label is ` {label:<12}: `, 15 columns — and
    /// the renderer positions the cursor by display
    /// width, so the click maps back the same way,
    /// clamped to the text). The Preset/Auth choice
    /// rows cycle forward, as a Right-arrow press
    /// does; the Replace/Delete key rows trigger
    /// their Enter actions (Delete's two-press arm
    /// still applies: a first click arms, a second
    /// confirms).
    pub(in crate::app) fn ai_form_click(&mut self, field: FormField, column: u16) {
        use unicode_width::UnicodeWidthChar as _;
        let Some(pos) = self
            .ai
            .form
            .as_ref()
            .and_then(|f| f.visible_fields().iter().position(|x| *x == field))
        else {
            return;
        };
        if let Some(f) = &mut self.ai.form {
            f.field = pos;
        }
        match field {
            FormField::Auth => self.ai_form_cycle_auth(1),
            FormField::ReplaceKey => self.ai_form_replace_key(),
            FormField::DeleteKey => self.ai_form_delete_key(),
            _ => {
                let inner_x = self.ai.rect.map(|r| r.x).unwrap_or(0);
                let want = column.saturating_sub(inner_x + 15) as usize;
                if let Some(f) = &mut self.ai.form {
                    f.key_delete_armed = false;
                    let mut idx = 0usize;
                    let mut width = 0usize;
                    if let Some(text) = f.text(field) {
                        for c in text.chars() {
                            let cw = c.width().unwrap_or(0);
                            if width + cw > want {
                                break;
                            }
                            width += cw;
                            idx += 1;
                        }
                    }
                    f.cursor = idx;
                }
            }
        }
    }

    /// Keys while the add-provider form is open: it
    /// owns them all.
    pub(super) fn handle_form_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        // The in-form plaintext-consent prompt
        // (follow-up 5) owns the keys while armed,
        // exactly as the credential form's does:
        // 'y' approves and retries the key store;
        // any other key stands it down (the store
        // does not happen; the already-created
        // provider stays, unauthenticated).
        if self.ai.form.as_ref().is_some_and(|f| f.consent_prompt) {
            match key.code {
                KeyCode::Char('y') => {
                    if let Some(form) = self.ai.form.take() {
                        self.ai_form_store_key(form, true);
                    }
                }
                _ => {
                    if let Some(f) = &mut self.ai.form {
                        f.consent_prompt = false;
                        f.error = Some(
                            "plaintext storage was not approved — the key was not stored"
                                .to_string(),
                        );
                    }
                }
            }
            return false;
        }
        let current = self.ai.form.as_ref().map(|f| f.current_field());
        match key.code {
            KeyCode::Esc => self.ai.form = None,
            KeyCode::Tab => self.ai_form_step(1),
            KeyCode::BackTab => self.ai_form_step(-1),
            // Up/Down are Tab/BackTab's twins
            // (follow-up 3): the same wrapping step
            // over the visible rows.
            KeyCode::Up => self.ai_form_step(-1),
            KeyCode::Down => self.ai_form_step(1),
            KeyCode::Enter => match current {
                Some(FormField::ReplaceKey) => self.ai_form_replace_key(),
                Some(FormField::DeleteKey) => self.ai_form_delete_key(),
                // Enter on the last non-key row
                // confirms (follow-up 4: there is no
                // Model row any more — in the add
                // form and a custom edit that is Auth
                // or the Env row under it; in the
                // preset edit it is Auth/Env, the key
                // rows sitting BEFORE them and
                // reached directly, never by
                // Enter-ing through).
                Some(field) if self
                    .ai
                    .form
                    .as_ref()
                    .is_some_and(|f| f.confirm_field() == field) =>
                {
                    self.ai_form_confirm()
                }
                _ => self.ai_form_step(1),
            },
            KeyCode::Backspace => self.ai_form_delete(-1),
            KeyCode::Delete => self.ai_form_delete(1),
            KeyCode::Left => match current {
                Some(FormField::Auth) => self.ai_form_cycle_auth(-1),
                _ => {
                    if let Some(f) = &mut self.ai.form {
                        f.cursor = f.cursor.saturating_sub(1);
                    }
                }
            },
            KeyCode::Right => match current {
                Some(FormField::Auth) => self.ai_form_cycle_auth(1),
                _ => {
                    if let Some(f) = &mut self.ai.form {
                        let field = f.current_field();
                        let n = f.text(field).map(|t| t.chars().count()).unwrap_or(0);
                        f.cursor = (f.cursor + 1).min(n);
                    }
                }
            },
            KeyCode::Home => {
                if let Some(f) = &mut self.ai.form {
                    f.cursor = 0;
                }
            }
            KeyCode::End => {
                if let Some(f) = &mut self.ai.form {
                    let field = f.current_field();
                    f.cursor = f.text(field).map(|t| t.chars().count()).unwrap_or(0);
                }
            }
            KeyCode::Char(_) if !ctrl => match current {
                Some(FormField::Auth) => self.ai_form_cycle_auth(1),
                Some(field) => {
                    if let Some(f) = &mut self.ai.form {
                        f.error = None;
                        f.key_delete_armed = false;
                        let pos = f.cursor;
                        if let Some(text) = f.text_mut(field) {
                            let byte = text
                                .char_indices()
                                .nth(pos)
                                .map(|(b, _)| b)
                                .unwrap_or(text.len());
                            let c = match key.code {
                                KeyCode::Char(c) => c,
                                _ => unreachable!(),
                            };
                            text.insert(byte, c);
                            f.cursor = pos + 1;
                        }
                    }
                }
                None => {}
            },
            _ => {}
        }
        false
    }

    /// Cycle the form's authentication method
    /// (Stored → Env → None, wrapping). Stored is
    /// the form's default; the visible rows follow
    /// the method (the env row exists only under
    /// Env, the key rows only under Stored in an
    /// edit).
    pub(super) fn ai_form_cycle_auth(&mut self, delta: i32) {
        if let Some(f) = &mut self.ai.form {
            f.error = None;
            f.key_delete_armed = false;
            const ORDER: [ai::AuthMethod; 3] = [
                ai::AuthMethod::Stored,
                ai::AuthMethod::Env,
                ai::AuthMethod::None,
            ];
            let pos = ORDER.iter().position(|m| *m == f.auth).unwrap_or(0);
            f.auth = ORDER[(pos as i32 + delta).rem_euclid(3) as usize];
            // The visible rows move with the method
            // (follow-up 5's order: the key row
            // exists only under Stored, the env row
            // only under Env), so the Auth row's
            // index changes under the focus —
            // re-land the focus on Auth itself.
            let fields = f.visible_fields();
            if let Some(pos) = fields.iter().position(|x| *x == FormField::Auth) {
                f.field = pos;
            }
            f.cursor = 0;
        }
    }

    /// Move the form's focus by one row (wrapping
    /// over the VISIBLE rows), landing the cursor
    /// at the row text's end.
    pub(super) fn ai_form_step(&mut self, delta: i32) {
        if let Some(f) = &mut self.ai.form {
            let len = f.visible_fields().len() as i32;
            f.field = (f.field as i32 + delta).rem_euclid(len) as usize;
            f.key_delete_armed = false;
            let field = f.current_field();
            f.cursor = f.text(field).map(|t| t.chars().count()).unwrap_or(0);
        }
    }

    /// Delete one char before (`dir < 0`) or after
    /// the form cursor in the focused TEXT row
    /// (choice and action rows have no text).
    pub(super) fn ai_form_delete(&mut self, dir: i32) {
        if let Some(f) = &mut self.ai.form {
            f.error = None;
            let field = f.current_field();
            let cursor = f.cursor;
            let Some(text) = f.text_mut(field) else {
                return;
            };
            let pos = if dir < 0 {
                if cursor == 0 {
                    return;
                }
                cursor - 1
            } else {
                cursor
            };
            let mut chars: Vec<char> = text.chars().collect();
            if pos < chars.len() {
                chars.remove(pos);
                *text = chars.into_iter().collect();
                if dir < 0 {
                    f.cursor -= 1;
                }
            }
        }
    }

    /// The edit form's Replace-key row (A6g
    /// completion): key replacement lives in the
    /// edit interface, not behind a shortcut. The
    /// row acts on the SAVED definition, so an
    /// unsaved edit is refused with the reason;
    /// a clean form closes and the masked
    /// credential form opens for the provider.
    pub(super) fn ai_form_replace_key(&mut self) {
        let Some(form) = self.ai.form.take() else {
            return;
        };
        let FormMode::Edit { original } = &form.mode else {
            return;
        };
        let original = original.clone();
        let Some(current) = self
            .ai
            .providers
            .iter()
            .find(|p| p.name == original)
            .cloned()
        else {
            self.ai_form_fail(form, format!("provider {original} is no longer in the list"));
            return;
        };
        if form.is_dirty(&current) {
            self.ai_form_fail(
                form,
                "save this edit first (Enter on the last field), then reopen the edit form to manage the key"
                    .to_string(),
            );
            return;
        }
        if let Some(idx) = self.ai.providers.iter().position(|p| p.name == original) {
            self.ai_open_credential_form_inner(idx, false);
        }
    }

    /// The edit form's Delete-key row (A6g
    /// completion): two-press, like the other
    /// destructive panel operations. The deletion
    /// itself runs through the management layer's
    /// wrapper (the shared helper the credential
    /// form's Ctrl+D uses) — the still-referenced
    /// protection included.
    pub(super) fn ai_form_delete_key(&mut self) {
        let Some(mut form) = self.ai.form.take() else {
            return;
        };
        let FormMode::Edit { original } = &form.mode else {
            return;
        };
        let original = original.clone();
        let Some(current) = self
            .ai
            .providers
            .iter()
            .find(|p| p.name == original)
            .cloned()
        else {
            self.ai_form_fail(form, format!("provider {original} is no longer in the list"));
            return;
        };
        if form.is_dirty(&current) {
            self.ai_form_fail(
                form,
                "save this edit first (Enter on the last field), then reopen the edit form to manage the key"
                    .to_string(),
            );
            return;
        }
        if !form.key_delete_armed {
            form.key_delete_armed = true;
            form.error = Some(format!(
                "press Enter again to delete the stored key for {original} — the provider stays, unauthenticated"
            ));
            self.ai.form = Some(form);
            return;
        }
        match self.ai_delete_credential(&original, &current.credential) {
            Ok(notice) => self.ai_notice(notice),
            Err(msg) => {
                form.key_delete_armed = false;
                self.ai_form_fail(form, msg);
            }
        }
    }

    /// Confirm the provider form (A6g step 4): the
    /// add and edit flows both run through the
    /// management layer — validation, the home
    /// decision, persistence, and activation are
    /// manage's; the form keeps the presentation
    /// (its field wording, and the outcome-to-
    /// notice mapping in the panel's voice). The
    /// validation RULES are manage's (the brief's
    /// split: rules in the core, wording in the
    /// host): the empty-name/endpoint refusal is
    /// worded here exactly as the form has always
    /// worded it, over manage's verdict.
    pub(super) fn ai_form_confirm(&mut self) {
        let Some(form) = self.ai.form.take() else {
            return;
        };
        match &form.mode {
            FormMode::Add | FormMode::PresetSetup => self.ai_form_confirm_add(form),
            FormMode::Edit { original } => {
                let original = original.clone();
                self.ai_form_confirm_edit(form, &original);
            }
        }
    }

    /// Reopen the form with an error (the confirm
    /// paths' shared failure shape).
    pub(super) fn ai_form_fail(&mut self, form: ProviderForm, msg: String) {
        self.ai.form = Some(ProviderForm {
            error: Some(msg),
            ..form
        });
    }

    /// The host wording for a management
    /// validation refusal the form presents: the
    /// empty-field rule and the duplicate rule
    /// keep the form's historical sentences (the
    /// brief's split — the rules are the core's,
    /// the wording is the host's); every other
    /// refusal carries manage's own wording.
    pub(super) fn validation_wording(failure: &gev_ai::manage::ValidationFailure, name: &str) -> String {
        use gev_ai::manage::ValidationFailure;
        match failure {
            ValidationFailure::EmptyName | ValidationFailure::EmptyBaseUrl => {
                "a provider needs a name and a base URL".to_string()
            }
            ValidationFailure::DuplicateName { .. } => {
                format!("a provider named {name} already exists")
            }
            other => other.to_string(),
        }
    }

    /// Confirm the form as an ADD (A6g step 4):
    /// `manage::add_provider` validates, appends
    /// to `ai.toml` when provably safe (else
    /// stores in state), and activates the new
    /// provider; the panel maps the outcome to
    /// its historical notices, reloads, and
    /// reopens the dropdown on the new provider
    /// with its models loading — the flow the
    /// form has always presented.
    pub(super) fn ai_form_confirm_add(&mut self, form: ProviderForm) {
        // Follow-up 5: once this form's add has
        // landed, a further confirm retries ONLY
        // the key store (the consent retry, or a
        // retry after a failed store) — the
        // provider is never re-added.
        if form.created_credential.is_some() {
            self.ai_form_store_key(form, false);
            return;
        }
        let name = form.name.trim().to_string();
        let base_url = form.base_url.trim().trim_end_matches('/').to_string();
        // No model from the form (follow-up 4): the
        // model is chosen afterwards in the model
        // dropdown (or typed via its manual row).
        let model = String::new();
        // The form's chosen method (A6g completion):
        // Stored is the default and carries an
        // internally generated credential id (the
        // user never sees or manages it); Env keeps
        // the typed variable NAME; None sends no
        // key. No derivation from the env field —
        // the method is what the form says it is.
        let auth = form.auth;
        let Some((ai_path, state_path)) = self.manage_paths() else {
            self.ai_form_fail(
                form,
                "provider management is unavailable (no state location)".to_string(),
            );
            return;
        };
        let (api_key_env, credential) = match auth {
            ai::AuthMethod::Stored => (
                String::new(),
                gev_ai::manage::generate_credential_id(&ai_path, &state_path, &name),
            ),
            ai::AuthMethod::Env => (form.api_key_env.trim().to_string(), String::new()),
            ai::AuthMethod::None => (String::new(), String::new()),
        };
        let provider = ai::Provider {
            name: name.clone(),
            base_url,
            model,
            api_key_env,
            auth,
            credential,
        };
        // The same-page key (follow-up 5) is
        // validated BEFORE anything is created —
        // the credential form's own pre-store
        // checks, applied to the form's endpoint:
        // a key that could never be stored fails
        // the confirm with nothing created, rather
        // than stranding a provider behind it.
        if auth == ai::AuthMethod::Stored && !form.api_key.is_empty() {
            if form.api_key.chars().any(|c| c.is_control()) {
                self.ai_form_fail(
                    form,
                    "the key contains characters a credential cannot hold".to_string(),
                );
                return;
            }
            if ai::endpoint_origin(&provider.base_url).is_none() {
                self.ai_form_fail(
                    form,
                    format!(
                        "{}'s endpoint has no usable origin — the key cannot be bound to it",
                        provider.name
                    ),
                );
                return;
            }
        }
        use gev_ai::manage::{AddDefinition, ManageFailure};
        // E1: under a named profile the add takes
        // the profile-scoped form — no global
        // activation (the remembered pick and every
        // removal block are legacy state the profile
        // regime never reads and must not move); the
        // selection is recorded into the profile by
        // `ai_scoped_select` in the landing below.
        let outcome = if self.ai_profile_regime() {
            gev_ai::manage::add_provider_for_profile(&ai_path, &state_path, &provider)
        } else {
            gev_ai::manage::add_provider(&ai_path, &state_path, &provider)
        };
        if let Some(backup) = &outcome.state_backup {
            self.ai_notice(format!(
                "the state file was malformed and was backed up to {}",
                backup.display()
            ));
        }
        match outcome.definition {
            AddDefinition::Rejected(failure) => {
                self.ai_form_fail(form, Self::validation_wording(&failure, &name));
                return;
            }
            AddDefinition::Failed(ManageFailure::Append(failure)) => {
                // A persistence failure is not the
                // fallback decision: nothing is
                // added anywhere; the form reopens
                // with the failure as what it is.
                self.ai_form_fail(
                    form,
                    format!("provider could not be saved to ai.toml: {failure}"),
                );
                return;
            }
            AddDefinition::Failed(failure) => {
                self.ai_form_fail(
                    form,
                    format!("provider could not be saved: {failure}"),
                );
                return;
            }
            AddDefinition::Appended {
                durability_uncertain,
            } => {
                if durability_uncertain {
                    // The entry IS in ai.toml; only
                    // its durability confirmation
                    // failed (the committed case,
                    // disclosed as such).
                    self.ai_notice(format!(
                        "provider {name} added (saved to ai.toml — durability unconfirmed)"
                    ));
                } else {
                    self.ai_notice(format!("provider {name} added (saved to ai.toml)"));
                }
            }
            AddDefinition::StoredInState {
                durability_uncertain,
            } => {
                if durability_uncertain {
                    self.ai_notice(format!(
                        "provider {name} added (stored in state.toml — durability unconfirmed)"
                    ));
                } else {
                    self.ai_notice(format!(
                        "provider {name} added (stored in state.toml — ai.toml could not be appended to safely)"
                    ));
                }
            }
            AddDefinition::AlreadyCommitted => {
                // A previous attempt's commit
                // landed (its confirmation may have
                // been the only casualty): the entry
                // is in effect, written once. (The
                // outcome does not say which home
                // holds it, and the notice does not
                // guess.)
                self.ai_notice(format!("provider {name} added (already saved)"));
            }
        }
        // The activation half, reported as it came:
        // a Pending activation is retried through
        // the selection-retry path (its intent is
        // exactly "make this the selection"); a
        // Failed one is announced — the provider
        // WAS added, and the session still shows
        // it active (below), but the recorded pick
        // is not its name.
        match outcome.selection {
            gev_ai::manage::SelectionHalf::Pending => {
                self.ai.pending_select = Some(PendingSelect {
                    name: name.clone(),
                    attempts: 0,
                });
                self.ai_notice(format!(
                    "making {name} the active provider is still unconfirmed; it will be retried"
                ));
            }
            gev_ai::manage::SelectionHalf::Failed(reason) => {
                self.ai_notice(format!(
                    "provider {name} was added, but it could not be made the active provider: {reason}"
                ));
            }
            _ => {}
        }
        // Land the session on the new provider, as
        // the form always has: reload what the
        // operation wrote, re-resolve, then take
        // the new provider as the session's active
        // one and open the dropdown on it with its
        // models loading.
        self.ai_reload_state();
        if self.ai_profile_regime() {
            // The scoped landing: the selection is
            // recorded into the bound profile (which
            // also lifts the new provider's own
            // removal block if one stood), and the
            // resolution refreshes through the one
            // path — the session lands on the new
            // provider because the PROFILE now names
            // it, not because any global state moved.
            self.ai_scoped_select(&name, &state_path);
        } else {
            self.ai_reresolve();
            if let Some(idx) = self.ai.providers.iter().position(|p| p.name == name) {
                self.ai.active_provider = idx;
            }
            if !self.ai_named_profile() {
                self.state_ai.provider = Some(name.clone());
            }
            if self
                .ai
                .selection_block
                .as_ref()
                .is_some_and(|b| b.provider_name == name)
            {
                self.ai.selection_block = None;
            }
            self.ai_apply_provider();
        }
        // The same-page key store (follow-up 5):
        // a Stored add whose page carried a typed
        // key stores it NOW, through the shared
        // store-with-consent helper — the separate
        // credential form never opens in a setup
        // flow. A consent refusal reopens THIS
        // form with the prompt armed (the provider
        // is already created; a later confirm
        // retries only the store). An empty key
        // row skips the store entirely: the
        // provider is created unauthenticated and
        // the provider-driven re-prompt remains
        // the fallback when it is next selected.
        if auth == ai::AuthMethod::Stored && !form.api_key.is_empty() {
            let mut form = form;
            form.created_credential = Some(provider.credential.clone());
            self.ai_form_store_key(form, false);
            return;
        }
        // The setup flow lands in the MODEL
        // dropdown (follow-up 4): discovery runs
        // for the new provider and picking the
        // model is the next step.
        self.ai_open_dropdown(DropMode::Models);
        if let Some(cfg) = self.ai.session.config().cloned() {
            if cfg.wants_key() && self.ai_key_for(&cfg).is_none() {
                self.ai_notice(format!(
                    "{}: key not set — {}",
                    cfg.provider_name,
                    key_setup_hint(&cfg)
                ));
            }
        }
    }

    /// Confirm the form as an EDIT (A6g step 4):
    /// the changed fields only become a
    /// `ProviderEdit` (an unchanged field is not
    /// the edit's business — `apply_edit`'s
    /// meaning-preserving rule for `auth` included:
    /// the form never sends one), addressed at the
    /// provider the form was opened with. A rename
    /// rides the same edit; manage migrates the
    /// selection with it.
    pub(super) fn ai_form_confirm_edit(&mut self, form: ProviderForm, original: &str) {
        let Some(current) = self
            .ai
            .providers
            .iter()
            .find(|p| p.name == original)
            .cloned()
        else {
            self.ai_form_fail(
                form,
                format!("provider {original} is no longer in the list"),
            );
            return;
        };
        let name = form.name.trim().to_string();
        let base_url = form.base_url.trim().trim_end_matches('/').to_string();
        let api_key_env = form.api_key_env.trim().to_string();
        let mut edit = gev_ai::manage::ProviderEdit::default();
        // A preset provider's name and endpoint are
        // the preset's (follow-up 4): the minimal
        // edit never sends them (nor a model — the
        // model lives in the model dropdown now).
        // The one exception is a URL-editable
        // preset's endpoint (Ollama): it is the
        // user's own address, so a change to it
        // rides the edit like any custom field.
        if !form.preset_provider && name != current.name {
            edit.new_name = Some(name.clone());
        }
        if (!form.preset_provider || form.preset_url_editable) && base_url != current.base_url {
            edit.base_url = Some(base_url);
        }
        // The method change (A6g completion): an
        // explicit form choice, never a derivation
        // and never silent. To Stored mints an
        // internal credential id when the definition
        // carries none (an existing reference — a
        // hand-written one included — is kept); away
        // from Stored clears the reference and
        // deletes NOTHING from the store (the old
        // credential is reported by the usual fate
        // paths if it ends up orphaned). The env
        // NAME rides along whenever the form's
        // method is Env and it changed.
        let became_stored = form.auth == ai::AuthMethod::Stored && current.auth != form.auth;
        if form.auth != current.auth {
            edit.auth = Some(form.auth.as_str().to_string());
            match form.auth {
                ai::AuthMethod::Stored => {
                    if current.credential.is_empty() {
                        let Some((ai_path, state_path)) = self.manage_paths() else {
                            self.ai_form_fail(
                                form,
                                "provider management is unavailable (no state location)"
                                    .to_string(),
                            );
                            return;
                        };
                        edit.credential = Some(gev_ai::manage::generate_credential_id(
                            &ai_path,
                            &state_path,
                            &name,
                        ));
                    }
                }
                ai::AuthMethod::Env => {
                    edit.credential = Some(String::new());
                    if api_key_env != current.api_key_env {
                        edit.api_key_env = Some(api_key_env);
                    }
                }
                ai::AuthMethod::None => {
                    edit.credential = Some(String::new());
                }
            }
        } else if form.auth == ai::AuthMethod::Env && api_key_env != current.api_key_env {
            edit.api_key_env = Some(api_key_env);
        }
        if edit == gev_ai::manage::ProviderEdit::default() {
            self.ai_notice(format!("{original}: nothing changed"));
            return;
        }
        let Some((ai_path, state_path)) = self.manage_paths() else {
            self.ai_form_fail(
                form,
                "provider management is unavailable (no state location)".to_string(),
            );
            return;
        };
        let store = self.ai.session.credential_store();
        let outcome = gev_ai::manage::edit_provider(
            &ai_path,
            &state_path,
            original,
            None,
            &edit,
            store.map(|s| s.as_ref()),
        );
        if let Some(backup) = &outcome.state_backup {
            self.ai_notice(format!(
                "the state file was malformed and was backed up to {}",
                backup.display()
            ));
        }
        use gev_ai::manage::{EditDefinition, Home};
        match outcome.definition {
            EditDefinition::Rejected(failure) => {
                self.ai_form_fail(form, Self::validation_wording(&failure, &name));
                return;
            }
            EditDefinition::Failed(failure) => {
                self.ai_form_fail(form, format!("provider could not be saved: {failure}"));
                return;
            }
            EditDefinition::NotFound => {
                self.ai_form_fail(
                    form,
                    format!("provider {original} no longer exists in either config"),
                );
                return;
            }
            EditDefinition::Unmanaged { reason, .. } => {
                self.ai_form_fail(
                    form,
                    format!(
                        "this entry can't be edited here: {reason} — edit ai.toml by hand"
                    ),
                );
                return;
            }
            EditDefinition::Edited {
                home,
                durability_uncertain,
            } => {
                let where_ = match home {
                    Home::AiToml => "ai.toml",
                    Home::State => "state.toml",
                };
                if durability_uncertain {
                    self.ai_notice(format!(
                        "provider {name} saved (in {where_} — durability unconfirmed)"
                    ));
                } else {
                    self.ai_notice(format!("provider {name} saved (in {where_})"));
                }
            }
            EditDefinition::AlreadyApplied { home } => {
                let where_ = match home {
                    Home::AiToml => "ai.toml",
                    Home::State => "state.toml",
                };
                self.ai_notice(format!(
                    "provider {name} already matches (saved in {where_})"
                ));
            }
        }
        // The facts a truthful report owes, in the
        // panel's voice.
        if outcome.facts.origin_rebind_required {
            self.ai_notice(format!(
                "{name}'s endpoint changed — its stored credential stays bound to the old endpoint and will be refused until the key is stored again (Ctrl+P, Enter to open it, then the edit form's Replace-key row)"
            ));
        }
        if outcome.facts.shadowed {
            self.ai_notice(format!(
                "note: another definition named {name} stands in the other config and still takes effect"
            ));
        }
        if outcome.facts.credential_resolves == Some(false) {
            self.ai_notice(format!(
                "{name}'s credential reference does not resolve to a stored credential"
            ));
        }
        match outcome.selection {
            gev_ai::manage::SelectionHalf::Pending => {
                self.ai_notice(format!(
                    "the selection migration for the rename is still unconfirmed — it completes on a later operation"
                ));
            }
            gev_ai::manage::SelectionHalf::Failed(reason) => {
                self.ai_notice(format!(
                    "the selection migration for the rename failed: {reason}"
                ));
            }
            _ => {}
        }
        self.ai_reload_state();
        self.ai_reresolve();
        // Landing after an edit (A6g completion):
        // a conversion to Stored with no credential
        // yet opens the masked key entry at once;
        // an edit of the ACTIVE provider re-runs
        // the selection check (its credential may
        // have become absent — e.g. a re-pointed
        // endpoint is NOT that case: it reports as
        // an origin mismatch and never prompts).
        if let Some(idx) = self.ai.providers.iter().position(|p| p.name == name) {
            if became_stored || idx == self.ai.active_provider {
                self.ai_maybe_prompt_credential(idx);
            }
        }
    }

    /// Open the provider form in edit mode for a
    /// provider (A6g step 4), prefilled with its
    /// current definition. Follow-up 4: a provider
    /// that matches a preset gets the MINIMAL view
    /// (key rows + Auth only — its name and
    /// endpoint are the preset's and are not
    /// editable here, and there is no Model row);
    /// a custom provider's edit shows Name + Base
    /// URL + Auth + the key rows. Focus starts on
    /// the first row of whichever view opens.
    pub(super) fn ai_open_edit_form(&mut self, idx: usize) {
        let Some(provider) = self.ai.providers.get(idx).cloned() else {
            return;
        };
        self.ai.dropdown = None;
        let preset_provider = provider_matches_preset(&provider);
        let cursor = provider.name.chars().count();
        let form = ProviderForm {
            name: provider.name.clone(),
            base_url: provider.base_url.clone(),
            auth: provider.auth,
            api_key_env: provider.api_key_env.clone(),
            api_key: String::new(),
            consent_prompt: false,
            created_credential: None,
            preset_provider,
            preset_url_editable: preset_url_editable(&provider),
            field: 0,
            cursor,
            error: None,
            mode: FormMode::Edit {
                original: provider.name.clone(),
            },
            key_delete_armed: false,
        };
        self.ai.form = Some(form);
    }

    /// The explicit credential-form open (A6g
    /// step 3, reshaped by the A6g completion and
    /// its follow-up): on a `stored` provider it
    /// opens the credential form. On an Env or None
    /// provider it is the CONVERSION path: the
    /// provider's edit form opens with Auth
    /// preselected to Stored (an explicit user
    /// choice, never a silent migration); confirming
    /// the edit lands the method change through the
    /// management layer and chains to the key entry.
    /// No key is bound to this any more (the Ctrl+K
    /// shortcut was removed as redundant — the
    /// provider-driven prompt and the edit form's
    /// key rows cover every ordinary workflow); it
    /// is retained as the programmatic explicit
    /// open/conversion entry.
    #[allow(dead_code)]
    pub(super) fn ai_open_credential_form(&mut self, idx: usize) {
        let Some(provider) = self.ai.providers.get(idx).cloned() else {
            return;
        };
        if provider.auth != ai::AuthMethod::Stored {
            let name = provider.name.clone();
            self.ai_open_edit_form(idx);
            if let Some(f) = &mut self.ai.form {
                f.auth = ai::AuthMethod::Stored;
                // Land the focus on the Auth row so
                // the preselection is what the user
                // sees first.
                let fields = f.visible_fields();
                if let Some(pos) = fields.iter().position(|x| *x == FormField::Auth) {
                    f.field = pos;
                }
                f.cursor = 0;
            }
            self.ai_notice(format!(
                "{name}: converting to stored authentication — confirm the edit, then enter the key"
            ));
            return;
        }
        if provider.credential.is_empty() {
            self.ai_notice(format!(
                "{} uses stored authentication but names no credential — its definition is invalid",
                provider.name
            ));
            return;
        }
        self.ai_open_credential_form_inner(idx, false);
    }

    /// Open the masked credential form for a stored
    /// provider (shared by the explicit open above,
    /// the edit form's key rows, and the
    /// provider-driven prompt).
    /// `setup_flow` marks the provider-driven opens:
    /// a successful store then runs model discovery
    /// and reopens the switcher on the models.
    pub(super) fn ai_open_credential_form_inner(&mut self, idx: usize, setup_flow: bool) {
        let Some(provider) = self.ai.providers.get(idx).cloned() else {
            return;
        };
        self.ai.dropdown = None;
        self.ai.credential_form = Some(CredentialForm {
            provider: provider.name.clone(),
            credential: provider.credential.clone(),
            key: String::new(),
            cursor: 0,
            consent_prompt: false,
            error: None,
            setup_flow,
        });
    }

    /// The provider-driven credential check (A6g
    /// completion, the core of the approved
    /// changes): run when a provider is SELECTED —
    /// a dropdown switch, an add/edit landing, or
    /// the panel opening on it. A Stored provider
    /// whose credential is genuinely ABSENT opens
    /// the masked key entry automatically — absence
    /// includes the not-yet-set-up state (no backend
    /// chosen yet under `auto`: nothing has ever
    /// been stored). Every
    /// other failure class is reported as itself
    /// and NEVER prompts for a key: the store being
    /// unavailable/denied/cancelled/damaged, an
    /// origin mismatch (the credential exists and
    /// is withheld — nothing is transmitted), and
    /// an insecure destination. An Env provider
    /// whose variable is missing is OFFERED
    /// conversion to Stored (via its edit form —
    /// an explicit choice, never silent). A None
    /// provider never prompts.
    /// Returns true when the credential form opened.
    pub(super) fn ai_maybe_prompt_credential(&mut self, idx: usize) -> bool {
        if self.ai.form.is_some() || self.ai.credential_form.is_some() {
            return false;
        }
        let Some(provider) = self.ai.providers.get(idx).cloned() else {
            return false;
        };
        let store = self.ai.session.credential_store().map(|s| s.as_ref());
        match provider.auth {
            ai::AuthMethod::Stored => {
                if provider.credential.is_empty() {
                    return false;
                }
                use ai::KeyResolution;
                let resolution = ai::resolve_provider_key_live(&provider, store);
                // No backend chosen yet (auto, no
                // pointer — a clean configuration)
                // resolves as StoreUnavailable, but
                // nothing has ever been stored there:
                // that is absence, and it prompts
                // (A6g completion follow-up 2). A
                // policy that cannot be read keeps
                // the store-unavailable report below.
                let resolution = if resolution == KeyResolution::StoreUnavailable
                    && self.ai_no_backend_chosen()
                {
                    KeyResolution::CredentialAbsent
                } else {
                    resolution
                };
                match resolution {
                    KeyResolution::Key(_) | KeyResolution::NoKey => false,
                    KeyResolution::CredentialAbsent => {
                        self.ai_open_credential_form_inner(idx, true);
                        true
                    }
                    KeyResolution::StoreUnavailable => {
                        self.ai_notice(format!(
                            "{}: the credential store isn't available, so its stored key can't be read — check the [gevcard] storage policy in ai.toml; no key was requested",
                            provider.name
                        ));
                        false
                    }
                    KeyResolution::StoreDenied => {
                        self.ai_notice(format!(
                            "{}: the credential store refused access to its stored key — no key was requested",
                            provider.name
                        ));
                        false
                    }
                    KeyResolution::StoreCancelled => {
                        self.ai_notice(format!(
                            "{}: credential store access was cancelled — no key was requested",
                            provider.name
                        ));
                        false
                    }
                    KeyResolution::StoreIntegrity => {
                        self.ai_notice(format!(
                            "{}: the stored credential's data is damaged or untrustworthy, so nothing was sent — no key was requested",
                            provider.name
                        ));
                        false
                    }
                    KeyResolution::OriginMismatch => {
                        self.ai_notice(format!(
                            "{} now points at {}, but its stored credential was bound to a different endpoint — it will not be sent there, and no key was requested; store the key again from the provider's edit form to bind it to this endpoint",
                            provider.name, provider.base_url
                        ));
                        false
                    }
                    KeyResolution::InsecureDestination => {
                        self.ai_notice(format!(
                            "{} uses plain HTTP ({}), and a stored credential is only ever sent over HTTPS (loopback HTTP is fine) — no key was requested",
                            provider.name, provider.base_url
                        ));
                        false
                    }
                    KeyResolution::Missing => false,
                }
            }
            ai::AuthMethod::Env => {
                if ai::resolve_provider_key_live(&provider, store) == ai::KeyResolution::Missing {
                    self.ai_notice(format!(
                        "{}: {} is not set — set it in your shell, or switch this provider to a stored key instead: select it, open it with Enter, cycle Auth to stored, and save (an explicit conversion; the masked key prompt follows saving, and nothing changes until you confirm the edit)",
                        provider.name, provider.api_key_env
                    ));
                }
                false
            }
            ai::AuthMethod::None => false,
        }
    }

    /// After a credential stores successfully
    /// (A6g completion): model discovery runs
    /// automatically for that provider — the
    /// `/models` fetch only, never a chat request
    /// and never the billable connection test. A
    /// stale cached list is dropped first, so the
    /// discovery uses the just-stored key. In
    /// setup flow the switcher reopens on the
    /// provider, its models loading, so the next
    /// step is picking one; if discovery fails the
    /// switcher's current-model row and the form's
    /// Model field remain the manual path — the
    /// flow never dead-ends on discovery.
    pub(super) fn ai_after_credential_stored(&mut self, provider_name: &str, setup_flow: bool) {
        // The store may have chosen the backend
        // just now (the first store under `auto`
        // persists the pointer): install that store
        // in this session, so the discovery below —
        // and later sends — resolve through it
        // instead of reporting it unavailable until
        // the panel is reopened (A6g completion
        // follow-up 2). A store already installed
        // makes this a no-op.
        self.ai_store_ensure();
        self.ai
            .models_cache
            .retain(|(n, _)| n != provider_name);
        if self.ai.models_for.as_deref() == Some(provider_name) {
            self.ai.models_for = None;
            self.ai.models_rx = None;
        }
        let Some(idx) = self.ai.providers.iter().position(|p| p.name == provider_name) else {
            return;
        };
        if idx != self.ai.active_provider {
            return;
        }
        self.ai_fetch_models();
        if setup_flow {
            // Setup continues in the MODEL dropdown
            // (follow-up 4): the provider is set up,
            // its models are loading, and picking
            // one is the next step.
            self.ai_open_dropdown(DropMode::Models);
        }
    }

    /// Keys while the stored-credential form is
    /// open: it owns them all. While the consent
    /// prompt is armed it owns them differently:
    /// `y` approves plaintext storage and retries
    /// the save; any other key stands down (the
    /// save does not happen).
    pub(super) fn handle_credential_form_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if self
            .ai
            .credential_form
            .as_ref()
            .is_some_and(|f| f.consent_prompt)
        {
            match key.code {
                KeyCode::Char('y') => self.ai_credential_save(true),
                _ => {
                    if let Some(f) = &mut self.ai.credential_form {
                        f.consent_prompt = false;
                        f.error = Some(
                            "plaintext storage was not approved — the key was not stored"
                                .to_string(),
                        );
                    }
                }
            }
            return false;
        }
        match key.code {
            KeyCode::Esc => {
                // Cancelling the provider-driven
                // prompt (A6g completion): the
                // provider stays configured and
                // selected, unauthenticated — and
                // selecting it again reopens this
                // prompt. (An explicit key-management
                // open cancels silently, as before:
                // a key may well already be stored.)
                if let Some(form) = self.ai.credential_form.take() {
                    if form.setup_flow {
                        self.ai_notice(format!(
                            "{}: no key stored — it stays configured but unauthenticated; select it again to enter a key",
                            form.provider
                        ));
                    }
                }
            }
            KeyCode::Enter => self.ai_credential_save(false),
            KeyCode::Char('d' | 'D') if ctrl => self.ai_credential_delete(),
            KeyCode::Backspace => {
                if let Some(f) = &mut self.ai.credential_form {
                    f.error = None;
                    if f.cursor > 0 {
                        let pos = f.cursor - 1;
                        let mut chars: Vec<char> = f.key.chars().collect();
                        chars.remove(pos);
                        f.key = chars.into_iter().collect();
                        f.cursor = pos;
                    }
                }
            }
            KeyCode::Delete => {
                if let Some(f) = &mut self.ai.credential_form {
                    f.error = None;
                    let pos = f.cursor;
                    let mut chars: Vec<char> = f.key.chars().collect();
                    if pos < chars.len() {
                        chars.remove(pos);
                        f.key = chars.into_iter().collect();
                    }
                }
            }
            KeyCode::Left => {
                if let Some(f) = &mut self.ai.credential_form {
                    f.cursor = f.cursor.saturating_sub(1);
                }
            }
            KeyCode::Right => {
                if let Some(f) = &mut self.ai.credential_form {
                    let n = f.key.chars().count();
                    f.cursor = (f.cursor + 1).min(n);
                }
            }
            KeyCode::Home => {
                if let Some(f) = &mut self.ai.credential_form {
                    f.cursor = 0;
                }
            }
            KeyCode::End => {
                if let Some(f) = &mut self.ai.credential_form {
                    f.cursor = f.key.chars().count();
                }
            }
            KeyCode::Char(c) if !ctrl => {
                if let Some(f) = &mut self.ai.credential_form {
                    f.error = None;
                    let pos = f.cursor;
                    let byte = f
                        .key
                        .char_indices()
                        .nth(pos)
                        .map(|(b, _)| b)
                        .unwrap_or(f.key.len());
                    f.key.insert(byte, c);
                    f.cursor = pos + 1;
                }
            }
            _ => {}
        }
        false
    }

    /// Store a key through the management layer's
    /// setup wrapper — THE store-with-consent step
    /// (A6g step 3, factored by follow-up 5 so the
    /// credential form and the provider form's
    /// same-page key row share exactly one
    /// implementation): envelope construction
    /// under the endpoint-origin binding, consent
    /// threading (`approved` is true only from a
    /// consent prompt's own 'y'), and the
    /// outcome-to-notice mapping for the landed
    /// cases (complete and partial alike). The
    /// caller owns what happens next for each
    /// class: discovery after a store, arming its
    /// consent prompt, or presenting the failure.
    pub(super) fn ai_store_key(
        &mut self,
        provider_name: &str,
        base_url: &str,
        credential: &str,
        key: &str,
        approved: bool,
    ) -> StoreAttempt {
        if key.chars().any(|c| c.is_control()) {
            return StoreAttempt::Failed(
                "the key contains characters a credential cannot hold".to_string(),
            );
        }
        // The envelope binds the key to the
        // provider's CURRENT endpoint origin (the
        // E4 origin binding): a key stored for one
        // endpoint never resolves for another.
        let Some(origin) = ai::endpoint_origin(base_url) else {
            return StoreAttempt::Failed(format!(
                "{provider_name}'s endpoint has no usable origin — the key cannot be bound to it"
            ));
        };
        let envelope = match ai::CredentialEnvelope::new(origin.canonical(), key.to_string()) {
            Ok(envelope) => envelope,
            Err(e) => return StoreAttempt::Failed(format!("the key cannot be stored: {e}")),
        };
        let Some((ai_path, _)) = self.manage_paths() else {
            return StoreAttempt::Failed(
                "no config location is available — the credential cannot be saved".to_string(),
            );
        };
        let consent = if approved {
            gev_ai::gevcard::PlaintextConsent::Approved
        } else {
            gev_ai::gevcard::PlaintextConsent::Withheld
        };
        use gev_ai::gevcard::{SetupOutcome, SetupRefusal};
        match gev_ai::manage::setup_credential(&ai_path, consent, credential, &envelope) {
            Ok(SetupOutcome::Complete { report, .. }) => {
                let backend = match report.backend {
                    gev_ai::gevcard::StorageBackend::Keyring => "the keyring",
                    gev_ai::gevcard::StorageBackend::File => {
                        "the plaintext file backend (gevcard.toml)"
                    }
                };
                let how = match report.credential {
                    gev_ai::gevcard::CredentialHalf::AlreadyStored => {
                        "was already stored"
                    }
                    gev_ai::gevcard::CredentialHalf::Stored(
                        ai::StoreWriteOutcome::CommittedUnconfirmed,
                    ) => "stored — durability unconfirmed",
                    gev_ai::gevcard::CredentialHalf::Stored(
                        ai::StoreWriteOutcome::Committed,
                    ) => "stored",
                };
                self.ai_notice(format!(
                    "credential {credential} for {provider_name} {how} in {backend}"
                ));
                StoreAttempt::Stored
            }
            Ok(SetupOutcome::Partial {
                report,
                pointer_failure,
            }) => {
                let backend = match report.backend {
                    gev_ai::gevcard::StorageBackend::Keyring => "the keyring",
                    gev_ai::gevcard::StorageBackend::File => {
                        "the plaintext file backend (gevcard.toml)"
                    }
                };
                self.ai_notice(format!(
                    "credential {credential} for {provider_name} was stored in {backend}, but the storage pointer could not be saved: {pointer_failure} — the credential may not be found until the [gevcard] policy in ai.toml is repaired"
                ));
                StoreAttempt::Stored
            }
            Ok(SetupOutcome::Refused(SetupRefusal::PlaintextNotApproved)) => {
                // The one refusal that is a question,
                // not an answer: the caller arms its
                // explicit consent prompt.
                StoreAttempt::ConsentNeeded
            }
            Ok(SetupOutcome::Refused(refusal)) => {
                StoreAttempt::Failed(format!("the credential was not stored: {refusal}"))
            }
            Err(failure) => {
                StoreAttempt::Failed(format!("the credential could not be saved: {failure}"))
            }
        }
    }

    /// The provider form's same-page key store
    /// (follow-up 5): the form's confirm created
    /// the provider (its reference is in
    /// `created_credential`), and this step stores
    /// the key typed on the page, through the
    /// shared helper. A landed store closes the
    /// flow into discovery + the model dropdown
    /// (the setup landing); a consent refusal
    /// reopens the form with its prompt armed; a
    /// failure reopens it with the error — a later
    /// confirm retries only this store.
    pub(super) fn ai_form_store_key(&mut self, form: ProviderForm, approved: bool) {
        let credential = form.created_credential.clone().unwrap_or_default();
        let name = form.name.trim().to_string();
        match self.ai_store_key(
            &name,
            form.base_url.trim().trim_end_matches('/'),
            &credential,
            &form.api_key,
            approved,
        ) {
            StoreAttempt::Stored => {
                self.ai_after_credential_stored(&name, true);
            }
            StoreAttempt::ConsentNeeded => {
                let mut form = form;
                form.consent_prompt = true;
                form.error = None;
                self.ai.form = Some(form);
            }
            StoreAttempt::Failed(msg) => {
                let mut form = form;
                form.consent_prompt = false;
                form.error = Some(msg);
                self.ai.form = Some(form);
            }
        }
    }

    /// Save the credential form's key (A6g step 3):
    /// the store itself is the shared helper's
    /// (`ai_store_key`); this surface owns its
    /// empty-key rule, the provider lookup (the
    /// envelope binds to the listed provider's
    /// current endpoint), and its outcome shapes —
    /// a refusal for want of approval arms the
    /// form's consent prompt; a partial landing is
    /// announced as the partial success it is (in
    /// the helper's notices).
    pub(super) fn ai_credential_save(&mut self, approved: bool) {
        let Some(form) = self.ai.credential_form.take() else {
            return;
        };
        let fail = |form: CredentialForm, msg: String, m: &mut Model| {
            m.ai.credential_form = Some(CredentialForm {
                error: Some(msg),
                ..form
            });
        };
        if form.key.is_empty() {
            fail(form, "enter the key first".to_string(), self);
            return;
        }
        let Some(provider) = self
            .ai
            .providers
            .iter()
            .find(|p| p.name == form.provider)
            .cloned()
        else {
            let msg = format!("provider {} is no longer in the list", form.provider);
            fail(form, msg, self);
            return;
        };
        match self.ai_store_key(
            &form.provider,
            &provider.base_url,
            &form.credential,
            &form.key,
            approved,
        ) {
            StoreAttempt::Stored => {
                // Discovery follows storage
                // automatically (A6g completion).
                self.ai_after_credential_stored(&form.provider, form.setup_flow);
            }
            StoreAttempt::ConsentNeeded => {
                self.ai.credential_form = Some(CredentialForm {
                    consent_prompt: true,
                    error: None,
                    ..form
                });
            }
            StoreAttempt::Failed(msg) => fail(form, msg, self),
        }
    }

    /// Delete a stored credential through the
    /// management layer's deletion wrapper (A6g
    /// step 3), shared by the credential form's
    /// Ctrl+D and the edit form's Delete-key row
    /// (A6g completion — one implementation, two
    /// surfaces). `Ok` carries the notice for a
    /// landed deletion (the store's own outcome
    /// classes reported as they came); `Err`
    /// carries the refusal wording (a
    /// still-referenced refusal names the providers
    /// that keep the credential alive).
    pub(super) fn ai_delete_credential(
        &mut self,
        provider_name: &str,
        credential: &str,
    ) -> Result<String, String> {
        let Some((ai_path, state_path)) = self.manage_paths() else {
            return Err(
                "no config location is available — the credential cannot be deleted"
                    .to_string(),
            );
        };
        use gev_ai::manage::CredentialDeleteOutcome;
        match gev_ai::manage::delete_stored_credential(
            &ai_path,
            &state_path,
            credential,
            provider_name,
        ) {
            Ok(CredentialDeleteOutcome::Deleted(ai::StoreDeleteOutcome::Deleted)) => Ok(format!(
                "the stored credential {credential} was deleted — {provider_name} now has no key in the store"
            )),
            Ok(CredentialDeleteOutcome::Deleted(ai::StoreDeleteOutcome::AlreadyAbsent)) => {
                Ok(format!(
                    "the stored credential {credential} was already absent — nothing to delete"
                ))
            }
            Ok(CredentialDeleteOutcome::Deleted(
                ai::StoreDeleteOutcome::DeletedUnconfirmed,
            )) => Ok(format!(
                "the stored credential {credential} was deleted — the deletion could not be confirmed"
            )),
            Ok(CredentialDeleteOutcome::StillReferenced { by }) => Err(format!(
                "the credential is still referenced by {} — it was not deleted",
                by.join(", ")
            )),
            Ok(CredentialDeleteOutcome::NoStoreInstalled) => Err(
                "no credential store is in force under the current [gevcard] policy — nothing to delete"
                    .to_string(),
            ),
            Ok(CredentialDeleteOutcome::StoreFailed(msg)) => {
                Err(format!("the credential could not be deleted: {msg}"))
            }
            Err(failure) => Err(format!("the credential could not be deleted: {failure}")),
        }
    }

    /// Delete the credential the form acts on
    /// (A6g step 3): the shared helper's outcome,
    /// mapped to this form's shapes — a landed
    /// deletion closes the form with its notice; a
    /// refusal reopens it with the error.
    pub(super) fn ai_credential_delete(&mut self) {
        let Some(form) = self.ai.credential_form.take() else {
            return;
        };
        match self.ai_delete_credential(&form.provider.clone(), &form.credential.clone()) {
            Ok(notice) => self.ai_notice(notice),
            Err(msg) => {
                self.ai.credential_form = Some(CredentialForm {
                    error: Some(msg),
                    ..form
                });
            }
        }
    }

    /// Remove a provider through the management
    /// layer (A6g step 4). The first Delete press
    /// arms (and says what will happen); the
    /// second, on the same provider, runs
    /// `manage::remove_provider` and reports the
    /// outcome as it came — the definition's fate,
    /// the selection half, a block the removal
    /// set, and the credential's fate are separate
    /// facts and are announced separately.
    ///
    /// The second press is GATED on the removal
    /// disclosure having actually been PRESENTED
    /// by a draw (C3.1 E3: the same
    /// confirmation-without-displayed-disclosure
    /// defect as the test arm — at constrained
    /// sizes the second Delete removed a provider
    /// whose `cannot be undone` clause was never
    /// drawn). A blocked press keeps the arm and
    /// the dropdown — enlarge the terminal and
    /// press Delete again.
    pub(super) fn ai_remove_provider(&mut self, idx: usize) {
        let Some(provider) = self.ai.providers.get(idx).cloned() else {
            return;
        };
        if self.ai.remove_arm.as_deref() != Some(provider.name.as_str()) {
            self.ai.remove_arm = Some(provider.name.clone());
            self.ai.remove_arm_shown = None;
            self.ai_notice(format!(
                "press Delete again to remove {} — its definition is deleted from its config; this cannot be undone from here",
                provider.name
            ));
            return;
        }
        if !presentation_authorizes(&self.ai.remove_arm_shown, &provider.name, self.term_size)
        {
            self.ai_notice(format!(
                "cannot remove {} yet: the removal warning does not fit this terminal size — enlarge the terminal, then press Delete again",
                provider.name
            ));
            return;
        }
        self.ai.remove_arm = None;
        self.ai.remove_arm_shown = None;
        self.ai.dropdown = None;
        let name = provider.name.clone();
        let Some((ai_path, state_path)) = self.manage_paths() else {
            self.ai_notice(
                "provider management is unavailable (no state location)".to_string(),
            );
            return;
        };
        let outcome = gev_ai::manage::remove_provider(&ai_path, &state_path, &name, None);
        if let Some(backup) = &outcome.state_backup {
            self.ai_notice(format!(
                "the state file was malformed and was backed up to {}",
                backup.display()
            ));
        }
        use gev_ai::manage::{CredentialFate, Home, RemoveDefinition};
        match outcome.definition {
            RemoveDefinition::Removed {
                home,
                durability_uncertain,
            } => {
                let where_ = match home {
                    Home::AiToml => "ai.toml",
                    Home::State => "state.toml",
                };
                if durability_uncertain {
                    self.ai_notice(format!(
                        "provider {name} removed (from {where_} — durability unconfirmed)"
                    ));
                } else {
                    self.ai_notice(format!("provider {name} removed (from {where_})"));
                }
            }
            RemoveDefinition::AlreadyApplied => {
                self.ai_notice(format!("provider {name} is already removed"));
            }
            RemoveDefinition::Unmanaged { reason, .. } => {
                self.ai_notice(format!(
                    "{name} can't be removed here: {reason} — edit ai.toml by hand"
                ));
                return;
            }
            RemoveDefinition::NotFound { .. } => {
                self.ai_notice(format!(
                    "provider {name} is not in either config — nothing to remove"
                ));
                return;
            }
            RemoveDefinition::Failed(failure) => {
                self.ai_notice(format!("provider {name} could not be removed: {failure}"));
                return;
            }
        }
        match outcome.selection {
            gev_ai::manage::SelectionHalf::Pending => {
                self.ai_notice(format!(
                    "{name}'s selection cleanup is still unconfirmed — removing it again completes it"
                ));
            }
            gev_ai::manage::SelectionHalf::Failed(reason) => {
                self.ai_notice(format!(
                    "{name}'s selection cleanup failed: {reason}"
                ));
            }
            _ => {}
        }
        if outcome.selection_blocked {
            self.ai_notice(format!(
                "{name} was the selected provider — sends stay blocked until you explicitly select a provider (Ctrl+P)"
            ));
        }
        match outcome.aftermath {
            Some(gev_ai::manage::EffectiveAftermath::Promoted {
                name: promoted,
                base_url,
                ..
            }) => {
                self.ai_notice(format!(
                    "the name {promoted} now stands for a different definition (endpoint {base_url})"
                ));
            }
            Some(gev_ai::manage::EffectiveAftermath::DefaultRestored) => {
                self.ai_notice(
                    "no providers remain — the built-in default provider stands in"
                        .to_string(),
                );
            }
            _ => {}
        }
        match outcome.credential {
            CredentialFate::StillReferenced { by } => {
                self.ai_notice(format!(
                    "{name}'s credential is still referenced by {} and was kept in the store",
                    by.join(", ")
                ));
            }
            CredentialFate::Orphaned => {
                self.ai_notice(format!(
                    "{name}'s stored credential is now orphaned — it stays in the credential store, referenced by no provider"
                ));
            }
            CredentialFate::NotApplicable => {}
        }
        self.ai_reload_state();
        self.ai_reresolve();
        // If the removal left the session blocked
        // (the removed name was the selection), say
        // so in the block's own terms, as the open
        // does.
        if let Some(cfg) = self.ai.session.config().cloned() {
            if let Some(block) = &cfg.selection_block {
                self.ai_notice(format!(
                    "the selected provider \"{}\" can't be used — sending is blocked until its definition is repaired or you select another provider (Ctrl+P)",
                    block.provider_name
                ));
            }
        }
    }

    /// Record, on each armed operation, that this
    /// draw actually PRESENTED its complete
    /// essential disclosure (C3.1 E3 corrective
    /// round). Called from `render_ai_panel` with
    /// the transcript area just rendered; the text
    /// is read back from the frame buffer itself —
    /// after the real composing, wrapping, windowing
    /// and clipping of that draw — so no geometry
    /// is predicted or recomputed here (the E2
    /// predictive gate, whose fit-math diverged
    /// from the inline-viewport draw at heights
    /// 8–11 and at 20 wide, is removed). A
    /// presentation names the operation's target
    /// and the terminal size in effect for this
    /// draw; it is the ONLY thing that authorizes
    /// the confirming press (see
    /// `presentation_authorizes`). This records
    /// presentations only — it never clears one:
    /// scrolling away after a successful
    /// presentation keeps the authorization (the
    /// contracted exemption), and every
    /// invalidation (resize via the size recorded
    /// here, target change via the name, arm
    /// replacement and the existing disarming
    /// events) is applied where the arm itself is
    /// armed, replaced or cleared.
    pub(super) fn note_disclosure_presentations(&mut self, frame: &mut Frame, area: Rect) {
        if self.ai.test_arm.is_none() && self.ai.remove_arm.is_none() {
            return;
        }
        let text = rendered_area_text(frame, area);
        let (tw, th) = self.term_size;
        if let Some(name) = self.ai.test_arm.clone() {
            // The essential disclosure is the one
            // this context renders: the pinned
            // front-loaded text in the suggestions
            // and the dropdown, the whole arm
            // notice in the plain transcript.
            let test_key = self.test_arm_key_label();
            let essential = if self.ai.dropdown.is_some() || self.cmd_suggestions().is_some() {
                test_arm_essential(&test_key, &name)
            } else {
                format!(
                    "testing {name} sends one minimal chat request, which can incur a provider charge — press {test_key} again to run it"
                )
            };
            if text.contains(&squash_ws(&essential)) {
                self.ai.test_arm_shown = Some((name, tw, th));
            }
        }
        if let Some(name) = self.ai.remove_arm.clone() {
            let essential =
                format!("press Del again to remove {name} — this cannot be undone");
            if text.contains(&squash_ws(&essential)) {
                self.ai.remove_arm_shown = Some((name, tw, th));
            }
        }
    }

    /// Test a provider's connection through the
    /// engine's `test_connection` (A6g step 4).
    /// The first Ctrl+T press discloses the
    /// possibly-billable chat step and arms; the
    /// second, on the same provider, runs the
    /// test on a thread (it performs real HTTP)
    /// and the report lands through the poll path
    /// — the two steps reported separately, as
    /// the operation reports them.
    ///
    /// The second press is GATED on the charge
    /// disclosure having actually been PRESENTED
    /// by a draw (C3.1 E3: presentation-based
    /// authorization replaces the E2 predictive
    /// fit-gate, whose geometry diverged from the
    /// real inline-viewport draw): a confirmation
    /// the user could not read must not dispatch.
    /// A blocked press keeps the arm — enlarge
    /// the terminal and press Ctrl+T again.
    pub(super) fn test_arm_key_label(&self) -> String {
        if self.ai.test_arm_key.is_empty() {
            "Ctrl+T".to_string()
        } else {
            self.ai.test_arm_key.clone()
        }
    }

    pub(super) fn ai_test_connection(&mut self, idx: usize, key_label: &str) {
        let Some(provider) = self.ai.providers.get(idx).cloned() else {
            return;
        };
        if self.ai.test_arm.as_deref() != Some(provider.name.as_str()) {
            self.ai.test_arm = Some(provider.name.clone());
            self.ai.test_arm_shown = None;
            self.ai.test_arm_key = key_label.to_string();
            self.ai_notice(format!(
                "testing {} sends one minimal chat request, which can incur a provider charge — press {key_label} again to run it",
                provider.name
            ));
            return;
        }
        if !presentation_authorizes(&self.ai.test_arm_shown, &provider.name, self.term_size) {
            if self.cmd_suggestions().is_some() {
                self.ai.cmd_notice = Some(format!(
                    "test blocked: charge warning does not fit · enlarge terminal, then {key_label} again"
                ));
            }
            self.ai_notice(format!(
                "cannot test {} yet: the charge warning does not fit this terminal size — enlarge the terminal, then press {key_label} again to run it",
                provider.name
            ));
            return;
        }
        self.ai.test_arm = None;
        self.ai.test_arm_shown = None;
        self.ai.test_arm_key.clear();
        if self.ai.test_rx.is_some() {
            self.ai_notice("a connection test is already running".to_string());
            return;
        }
        let key = self.ai_provider_key_for(&provider);
        let (tx, rx) = std::sync::mpsc::channel();
        let name = provider.name.clone();
        let sent_name = name.clone();
        std::thread::spawn(move || {
            let report = ai::test_connection(&provider, key.as_deref());
            let _ = tx.send((sent_name, report));
        });
        self.ai.test_rx = Some(rx);
        self.ai_notice(format!("testing {name}'s connection…"));
    }

    /// Drain a finished connection test into
    /// notices (called on every event-loop
    /// iteration, alongside the model fetch).
    pub(super) fn poll_ai_test(&mut self) {
        let Some(rx) = self.ai.test_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok((name, report)) => {
                match report.models {
                    ai::ModelsStep::Ok { count } => {
                        self.ai_notice(format!(
                            "{name}: models endpoint OK ({count} models)"
                        ));
                    }
                    ai::ModelsStep::Unsupported => {
                        self.ai_notice(format!(
                            "{name}: the endpoint does not offer model discovery — chat may still work"
                        ));
                    }
                    ai::ModelsStep::Failed(e) => {
                        self.ai_notice(format!("{name}: model discovery failed — {e}"));
                    }
                }
                match report.chat {
                    ai::ChatStep::Ok => {
                        self.ai_notice(format!(
                            "{name}: chat request OK — the provider answers"
                        ));
                    }
                    ai::ChatStep::NotRunNoModel => {
                        self.ai_notice(format!(
                            "{name}: no model is chosen for it, so no chat request was sent"
                        ));
                    }
                    ai::ChatStep::Failed(e) => {
                        self.ai_notice(format!("{name}: chat request failed — {e}"));
                    }
                }
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.ai.test_rx = Some(rx);
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.ai_notice("the connection test ended unexpectedly".to_string());
            }
        }
    }

    /// Render the add-provider form into the panel's
    /// inner rect; returns the text cursor position for
    /// the focused field.
    pub(super) fn render_ai_form(
        &mut self,
        frame: &mut Frame,
        inner: Rect,
        ui: &crate::theme::UiTheme,
    ) -> (u16, u16) {
        use unicode_width::UnicodeWidthChar as _;
        let form = self.ai.form.as_ref().expect("the form is open");
        let accent = Style::default()
            .fg(ui.accent)
            .add_modifier(Modifier::BOLD);
        let muted = Style::default().fg(Color::DarkGray);
        let title = match &form.mode {
            FormMode::Add => " add provider".to_string(),
            FormMode::PresetSetup => format!(" add provider — {}", form.name),
            FormMode::Edit { original } => format!(" edit provider — {original}"),
        };
        let mut lines: Vec<Line<'static>> =
            vec![Line::from(Span::styled(title, accent))];
        let mut cursor = (inner.x, inner.y);
        // The visible rows (follow-up 4): each
        // row's label, shown value (or its hint when
        // empty), and whether it takes text. A
        // preset provider's edit leads with an
        // "API KEY:" section header over the key
        // rows — the whole view is those rows plus
        // Auth, per Jojo's sketch.
        let rows: Vec<(&str, String, Option<&str>)> = form
            .visible_fields()
            .iter()
            .map(|field| match field {
                FormField::Name => (
                    "Name",
                    form.name.clone(),
                    Some("e.g. Ollama (local)"),
                ),
                FormField::BaseUrl => (
                    "Base URL",
                    form.base_url.clone(),
                    Some("e.g. http://localhost:11434/v1"),
                ),
                FormField::ApiKey => (
                    "API key",
                    // The key itself is NEVER
                    // rendered (follow-up 5): one
                    // bullet per typed char is all
                    // that reaches the screen.
                    "•".repeat(form.api_key.chars().count()),
                    Some("the key — masked; kept in the credential store, never in a config file"),
                ),
                FormField::Auth => (
                    "Auth",
                    match form.auth {
                        ai::AuthMethod::Stored => "stored".to_string(),
                        ai::AuthMethod::Env => "env".to_string(),
                        ai::AuthMethod::None => "none".to_string(),
                    },
                    Some(match form.auth {
                        ai::AuthMethod::Stored => {
                            if matches!(form.mode, FormMode::Add | FormMode::PresetSetup) {
                                "←/→ change — how the key is kept, not the key itself; Stored takes the key right here, in the API key row (masked)"
                            } else {
                                "←/→ change — how the key is kept, not the key itself; after saving, a masked prompt asks for the key"
                            }
                        }
                        ai::AuthMethod::Env => {
                            "←/→ change — the key stays in your shell, named by the next field"
                        }
                        ai::AuthMethod::None => "←/→ change — no key is sent",
                    }),
                ),
                FormField::Env => (
                    "API key env",
                    form.api_key_env.clone(),
                    Some("the env var NAME — never the key itself"),
                ),
                FormField::ReplaceKey => (
                    "Replace key",
                    "Enter — type a new key (masked entry opens)".to_string(),
                    None,
                ),
                FormField::DeleteKey => (
                    "Delete key",
                    if form.key_delete_armed {
                        "Enter again — really delete the stored key".to_string()
                    } else {
                        "Enter — delete the stored key".to_string()
                    },
                    None,
                ),
            })
            .collect();
        // Record the row hits for the mouse as the
        // lines are built (follow-up 3's pattern,
        // follow-up 4's extra header line): a
        // field's hit row is the terminal row its
        // line lands on.
        let mut hits: Vec<(u16, FormField)> = Vec::new();
        for (i, (label, value, hint)) in rows.iter().enumerate() {
            let field = form.visible_fields()[i];
            if form.preset_provider && field == FormField::ReplaceKey {
                lines.push(Line::from(Span::styled(" API KEY:".to_string(), accent)));
            }
            let active = i == form.field;
            let label_style = if active { accent } else { muted };
            let mut spans = vec![Span::styled(format!(" {label:<12}: "), label_style)];
            if value.is_empty() {
                spans.push(Span::styled(hint.unwrap_or("").to_string(), muted));
            } else {
                spans.push(Span::raw(value.clone()));
                if active {
                    if let Some(hint) = hint {
                        if matches!(form.current_field(), FormField::Auth) {
                            spans.push(Span::styled(format!("  ({hint})"), muted));
                        }
                    }
                }
            }
            hits.push((inner.y + lines.len() as u16, field));
            if active {
                let before: usize = value
                    .chars()
                    .take(form.cursor)
                    .map(|c| c.width().unwrap_or(0))
                    .sum();
                cursor = (
                    inner.x + 15 + before as u16,
                    inner.y + lines.len() as u16,
                );
            }
            lines.push(Line::from(spans));
        }
        self.ai.form_hits = hits;
        lines.push(Line::from(""));
        if form.consent_prompt {
            // The in-form consent question
            // (follow-up 5): the same wording the
            // credential form asks with.
            lines.push(Line::from(Span::styled(
                " storing this key would use the plaintext file backend (gevcard.toml, owner-only permissions) — press y to approve, any other key to cancel",
                accent,
            )));
        } else {
            lines.push(Line::from(Span::styled(
                " Tab/↑/↓ move · ←/→ change a choice · click a row to jump to it · Enter confirm · Esc cancel — stored is the default: a stored key is typed right here (masked) and never written to a config file",
                muted,
            )));
        }
        if let Some(error) = &form.error {
            lines.push(Line::from(Span::styled(format!(" ! {error}"), accent)));
        }
        frame.render_widget(Paragraph::new(lines), inner);
        (
            cursor.0.min(inner.x + inner.width.saturating_sub(1)),
            cursor.1.min(inner.y + inner.height.saturating_sub(1)),
        )
    }

    /// Render the stored-credential form into the
    /// panel's inner rect; returns the text cursor
    /// position in the masked key field. The key
    /// itself is NEVER rendered — one bullet per
    /// char is all that ever reaches the screen.
    pub(super) fn render_credential_form(
        &self,
        frame: &mut Frame,
        inner: Rect,
        ui: &crate::theme::UiTheme,
    ) -> (u16, u16) {
        use unicode_width::UnicodeWidthChar as _;
        let form = self.ai.credential_form.as_ref().expect("the form is open");
        let accent = Style::default()
            .fg(ui.accent)
            .add_modifier(Modifier::BOLD);
        let muted = Style::default().fg(Color::DarkGray);
        let masked: String = form.key.chars().map(|_| '•').collect();
        let mut lines: Vec<Line<'static>> = vec![
            Line::from(Span::styled(
                format!(" stored credential — {}", form.provider),
                accent,
            )),
            Line::from(vec![
                Span::styled(" Credential : ".to_string(), muted),
                Span::raw(form.credential.clone()),
            ]),
            Line::from(vec![
                Span::styled(" Key        : ".to_string(), accent),
                Span::raw(if form.key.is_empty() {
                    "the key — it is never shown or written to a config file".to_string()
                } else {
                    masked
                }),
            ]),
            Line::from(""),
        ];
        if form.consent_prompt {
            lines.push(Line::from(Span::styled(
                " storing this key would use the plaintext file backend (gevcard.toml, owner-only permissions) — press y to approve, any other key to cancel",
                accent,
            )));
        } else {
            lines.push(Line::from(Span::styled(
                " Enter store the key · Ctrl+D delete the stored key · Esc cancel — the key goes to the credential store only, bound to this provider's endpoint",
                muted,
            )));
        }
        if let Some(error) = &form.error {
            lines.push(Line::from(Span::styled(format!(" ! {error}"), accent)));
        }
        frame.render_widget(Paragraph::new(lines), inner);
        let before: usize = form
            .key
            .chars()
            .take(form.cursor)
            .map(|c| c.width().unwrap_or(0))
            .sum();
        (
            (inner.x + 14 + before as u16).min(inner.x + inner.width.saturating_sub(1)),
            (inner.y + 2).min(inner.y + inner.height.saturating_sub(1)),
        )
    }
}
