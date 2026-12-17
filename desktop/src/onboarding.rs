use crate::selectable_text::selectable_text;
use crate::theme::{
    card_box, chip_box, panel_box, primary_button, subtle_button, txt as text, Palette, EMOJI_FONT,
};
use crate::visual_hash::{visual_hash_badge, IdBadgeAction};
use iced::widget::{
    button, checkbox, column, container, horizontal_rule, horizontal_space, image as iced_image,
    mouse_area, row, scrollable, text_input, Row,
};
use iced::{Alignment, Background, Color, ContentFit, Element, Font, Length};
use qrcode::{EcLevel, QrCode};
use std::time::Instant;
use subverse_core::{
    AvatarUpload, ContactProvenance, DeviceDelegationInfo, IntroIdentityChoice, IntroPolicy,
    OnboardingStage, OnboardingStatus, PairDeviceStage, ParsedProfileDraft, PersonaInfo,
    ProfileFieldItem, ProfileFieldKind, QrIntroStage,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WelcomeChoice {
    Landing,
    CollectingEntropy,
    RestoringMnemonic,
    PairingNewDevice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProfileModalMode {
    CreateNew,
    EditActive,
}

#[derive(Debug, Clone)]
pub struct PendingOnlineAccept {
    pub invite_id: String,
    pub introducer_name: String,
    pub subject_address: String,
    pub local_name: String,
    pub note: Option<String>,
    pub intro_policy: IntroPolicy,
}

#[derive(Debug, Clone, Default)]
pub struct BrokerIntroModalState {
    pub open: bool,
    pub party_a_address: Option<String>,
    pub party_b_address: Option<String>,
    pub note: String,
    pub error: Option<String>,
}

pub struct OnboardingUiState {
    pub status: OnboardingStatus,
    pub welcome_choice: WelcomeChoice,
    pub started_instant: Instant,
    pub backup_quiz_step: bool,
    pub backup_quiz_failed: bool,
    pub accept_lost_key_risk: bool,
    pub quiz_word_a: String,
    pub quiz_word_b: String,
    pub restore_phrase: String,
    pub restore_passphrase: String,
    pub restore_suggestions: Vec<String>,
    pub profile_display_name: String,
    pub profile_bio: String,
    pub profile_fields: Vec<ProfileFieldItem>,
    pub private_shipping: String,
    pub save_shipping_privately: bool,
    pub avatar_upload: Option<AvatarUpload>,
    pub avatar_preview: Option<iced_image::Handle>,
    pub profile_modal_open: bool,
    pub profile_modal_mode: ProfileModalMode,
    pub profile_avatar_glyph: String,
    pub profile_avatar_cleared: bool,
    pub error: Option<String>,

    // QR Introduction modal state
    pub qr_modal_open: bool,
    pub qr_stage: QrIntroStage,
    pub qr_image: Option<(String, iced_image::Handle)>,
    pub scan_uri_input: String,
    pub qr_confirm_name: String,
    pub qr_intro_policy: IntroPolicy,
    pub qr_error: Option<String>,
    pub qr_personas: Vec<PersonaInfo>,
    pub qr_identity_choice: IntroIdentityChoice,
    pub qr_new_persona_name: String,
    pub qr_new_persona_glyph: String,

    // Online introduction confirmation modal
    pub online_accept: Option<PendingOnlineAccept>,

    // Brokered introduction composer modal
    pub broker_intro: BrokerIntroModalState,

    // Device pairing modal / wizard state
    pub pair_stage: PairDeviceStage,
    pub pair_qr_image: Option<(String, iced_image::Handle)>,
    pub pair_modal_open: bool,
    pub pair_uri_input: String,
    pub pair_error: Option<String>,

    // Delegation upgrade modal state
    pub upgrade_modal_open: bool,
    pub upgrade_phrase: String,
    pub upgrade_passphrase: String,
    pub upgrade_error: Option<String>,
}

impl OnboardingUiState {
    pub fn new(initial_status: OnboardingStatus, default_name: &str) -> Self {
        let mut s = Self {
            status: initial_status,
            welcome_choice: WelcomeChoice::Landing,
            started_instant: Instant::now(),
            backup_quiz_step: false,
            backup_quiz_failed: false,
            accept_lost_key_risk: false,
            quiz_word_a: String::new(),
            quiz_word_b: String::new(),
            restore_phrase: String::new(),
            restore_passphrase: String::new(),
            restore_suggestions: Vec::new(),
            profile_display_name: default_name.to_string(),
            profile_bio: String::new(),
            profile_fields: Self::default_blank_profile_fields(),
            private_shipping: String::new(),
            save_shipping_privately: true,
            avatar_upload: None,
            avatar_preview: None,
            profile_modal_open: false,
            profile_modal_mode: ProfileModalMode::CreateNew,
            profile_avatar_glyph: "🙂".to_string(),
            profile_avatar_cleared: false,
            error: None,
            qr_modal_open: false,
            qr_stage: QrIntroStage::Idle,
            qr_image: None,
            scan_uri_input: String::new(),
            qr_confirm_name: String::new(),
            qr_intro_policy: IntroPolicy::Ask,
            qr_error: None,
            qr_personas: Vec::new(),
            qr_identity_choice: IntroIdentityChoice::Existing {
                root_address: String::new(),
            },
            qr_new_persona_name: String::new(),
            qr_new_persona_glyph: "🙂".to_string(),
            online_accept: None,
            broker_intro: BrokerIntroModalState::default(),
            pair_stage: PairDeviceStage::Idle,
            pair_qr_image: None,
            pair_modal_open: false,
            pair_uri_input: String::new(),
            pair_error: None,
            upgrade_modal_open: false,
            upgrade_phrase: String::new(),
            upgrade_passphrase: String::new(),
            upgrade_error: None,
        };
        s.sync_qr_cache();
        s
    }

    pub fn default_blank_profile_fields() -> Vec<ProfileFieldItem> {
        vec![
            ProfileFieldItem {
                kind: ProfileFieldKind::Phone,
                label: "Phone".to_string(),
                value: String::new(),
                publish_public: false,
            },
            ProfileFieldItem {
                kind: ProfileFieldKind::Email,
                label: "Email".to_string(),
                value: String::new(),
                publish_public: false,
            },
            ProfileFieldItem {
                kind: ProfileFieldKind::Organization,
                label: "Organization".to_string(),
                value: String::new(),
                publish_public: false,
            },
        ]
    }

    pub fn open_create_persona_modal(
        &mut self,
        initial_name: &str,
        initial_glyph: &str,
        private_shipping: String,
    ) {
        self.profile_modal_open = true;
        self.profile_modal_mode = ProfileModalMode::CreateNew;
        self.profile_display_name = initial_name.to_string();
        self.profile_avatar_glyph = if initial_glyph.trim().is_empty() {
            "🙂".to_string()
        } else {
            initial_glyph.trim().to_string()
        };
        self.profile_bio.clear();
        self.profile_fields = Self::default_blank_profile_fields();
        self.private_shipping = private_shipping;
        self.save_shipping_privately = true;
        self.avatar_upload = None;
        self.avatar_preview = None;
        self.profile_avatar_cleared = false;
        self.error = None;
    }

    pub fn open_edit_persona_modal(
        &mut self,
        draft: ParsedProfileDraft,
        glyph: &str,
        avatar_preview: Option<iced_image::Handle>,
    ) {
        self.profile_modal_open = true;
        self.profile_modal_mode = ProfileModalMode::EditActive;
        self.profile_display_name = draft.display_name;
        self.profile_avatar_glyph = if glyph.trim().is_empty() {
            "🙂".to_string()
        } else {
            glyph.trim().to_string()
        };
        self.profile_bio = draft.bio;
        self.profile_fields = if draft.fields.is_empty() {
            Self::default_blank_profile_fields()
        } else {
            draft.fields
        };
        self.private_shipping = draft.private_shipping_address;
        self.save_shipping_privately = draft.save_shipping_privately;
        self.avatar_upload = None;
        self.avatar_preview = avatar_preview;
        self.profile_avatar_cleared = false;
        self.error = None;
    }

    pub fn apply_vcard_draft(&mut self, draft: ParsedProfileDraft) {
        if !draft.display_name.trim().is_empty() {
            self.profile_display_name = draft.display_name;
        }
        if !draft.bio.trim().is_empty() {
            self.profile_bio = draft.bio;
        }
        if !draft.fields.is_empty() {
            self.profile_fields = draft.fields;
        }
        if !draft.private_shipping_address.trim().is_empty() {
            self.private_shipping = draft.private_shipping_address;
            self.save_shipping_privately = draft.save_shipping_privately;
        }
    }

    pub fn sync_qr_stage(&mut self, next: QrIntroStage) {
        if let QrIntroStage::Confirming {
            ref peer_display_name,
            ..
        } = next
        {
            if !matches!(self.qr_stage, QrIntroStage::Confirming { .. }) {
                self.qr_confirm_name = peer_display_name.clone();
                self.qr_intro_policy = IntroPolicy::Ask; // Default Ask for in-person QR intros!
                self.qr_modal_open = true;
            }
        }
        if matches!(next, QrIntroStage::Completed { .. }) {
            self.qr_modal_open = false;
            self.scan_uri_input.clear();
            self.qr_error = None;
        }
        self.qr_stage = next;
        self.sync_qr_cache();
    }

    fn sync_qr_cache(&mut self) {
        if let QrIntroStage::WaitingForScan { ref qr_payload, .. } = self.qr_stage {
            let needs_rebuild = self
                .qr_image
                .as_ref()
                .map(|(cached, _)| cached != qr_payload)
                .unwrap_or(true);
            if needs_rebuild {
                self.qr_image = qr_payload_to_handle(qr_payload).map(|h| (qr_payload.clone(), h));
            }
        } else {
            self.qr_image = None;
        }
    }

    pub fn sync_pair_stage(&mut self, next: PairDeviceStage) {
        if matches!(next, PairDeviceStage::Completed { .. }) {
            self.pair_modal_open = false;
            self.pair_uri_input.clear();
            self.pair_error = None;
        }
        if let PairDeviceStage::WaitingForExistingDevice { ref qr_payload, .. } = next {
            let needs_rebuild = self
                .pair_qr_image
                .as_ref()
                .map(|(cached, _)| cached != qr_payload)
                .unwrap_or(true);
            if needs_rebuild {
                self.pair_qr_image =
                    qr_payload_to_handle(qr_payload).map(|h| (qr_payload.clone(), h));
            }
        } else {
            self.pair_qr_image = None;
        }
        self.pair_stage = next;
    }
}

pub fn qr_payload_to_handle(payload: &str) -> Option<iced_image::Handle> {
    let code = QrCode::with_error_correction_level(payload.as_bytes(), EcLevel::M).ok()?;
    let width = code.width();
    let quiet = 4usize;
    let scale = 6usize;
    let total_modules = width + quiet * 2;
    let img_px = total_modules * scale;
    let colors = code.to_colors();

    let mut rgba = vec![255u8; img_px * img_px * 4];
    for my in 0..width {
        for mx in 0..width {
            if colors[my * width + mx] == qrcode::Color::Dark {
                let py0 = (my + quiet) * scale;
                let px0 = (mx + quiet) * scale;
                for dy in 0..scale {
                    for dx in 0..scale {
                        let off = ((py0 + dy) * img_px + (px0 + dx)) * 4;
                        rgba[off] = 16;
                        rgba[off + 1] = 20;
                        rgba[off + 2] = 28;
                        rgba[off + 3] = 255;
                    }
                }
            }
        }
    }
    Some(iced_image::Handle::from_rgba(
        img_px as u32,
        img_px as u32,
        rgba,
    ))
}

#[derive(Debug, Clone)]
pub enum OnboardingAction {
    ChooseCreateNew,
    ChooseRestore,
    BackToLanding,
    EntropySwirl,
    GenerateSeed,
    ProceedToBackupQuiz,
    BackToBackupWords,
    RevealBackupRiskEscape,
    AcceptLostKeyRiskToggled(bool),
    SkipBackupAcceptingRisk,
    QuizWordAChanged(String),
    QuizWordBChanged(String),
    ConfirmBackup,
    RestorePhraseChanged(String),
    RestorePassphraseChanged(String),
    ApplySuggestedWord(String),
    SubmitRestore,
    PickVcardFile,
    PickAvatarFile,
    ClearAvatar,
    DisplayNameChanged(String),
    ProfileGlyphChanged(String),
    BioChanged(String),
    FieldValueChanged(usize, String),
    FieldPublicToggled(usize, bool),
    AddContactField(ProfileFieldKind),
    PrivateShippingChanged(String),
    SaveShippingPrivatelyToggled(bool),
    CompleteProfile,
    CloseProfileModal,

    // QR Introduce modal
    CloseQrModal,
    CopyQrPayload(String),
    ScanUriChanged(String),
    SubmitScannedQr,
    QrSelectExistingPersona(String),
    QrSelectFreshAnon,
    QrSelectNewNamedMode,
    QrNewPersonaNameChanged(String),
    QrNewPersonaGlyphChanged(String),
    QrCreateAndSelectNewNamed,
    QrConfirmNameChanged(String),
    QrIntroPolicyChanged(IntroPolicy),
    ConfirmQrIntro(String),

    // Online Intro Confirmation modal
    OnlineLocalNameChanged(String),
    OnlineIntroPolicyChanged(IntroPolicy),
    ConfirmOnlineIntro,
    CancelOnlineIntro,

    // Brokered Introduction composer modal
    CloseBrokerIntroModal,
    BrokerSelectPartyA(String),
    BrokerSelectPartyB(String),
    BrokerNoteChanged(String),
    SubmitBrokerIntro,

    // Device pairing & 1-hop delegation upgrade
    ChoosePairDevice,
    CopyPairQrPayload(String),
    OpenLinkDeviceModal,
    CloseLinkDeviceModal,
    PairUriChanged(String),
    SubmitPairUri,
    ConfirmDevicePair(String),
    OpenUpgradeModal,
    CloseUpgradeModal,
    UpgradePhraseChanged(String),
    UpgradePassphraseChanged(String),
    SubmitUpgradeDelegation,

    // Visual hash / ID badge interactions
    IdBadge(IdBadgeAction),
}

pub fn view_onboarding_overlay<'a>(
    ui: &'a OnboardingUiState,
    dark: bool,
) -> Element<'a, OnboardingAction> {
    let p = Palette::for_theme(dark);

    let card_body: Element<'a, OnboardingAction> = match &ui.status.stage {
        OnboardingStage::Unprovisioned => match ui.welcome_choice {
            WelcomeChoice::Landing => column![
                text("Welcome to Subverse").size(24).color(p.text_primary),
                text(
                    "Your Subverse identity, social graph, and encrypted Vault belong strictly to you. \
                     There are no central accounts, passwords, or servers."
                )
                .size(13)
                .color(p.text_muted),
                horizontal_rule(1),
                column![
                    button(
                        column![
                            text("✨ Create New Subverse Identity").size(15),
                            text(
                                "Mix OS hardware randomness with your own live keystrokes & mouse motion, \
                                 generate a 12-word paper recovery phrase, and delegate a hot device key."
                            )
                            .size(12)
                            .color(p.text_muted),
                        ]
                        .spacing(4),
                    )
                    .padding(14)
                    .width(Length::Fill)
                    .style(primary_button(dark, 10.0))
                    .on_press(OnboardingAction::ChooseCreateNew),
                    button(
                        column![
                            text("🔑 Restore from 12-Word Recovery Phrase").size(15),
                            text(
                                "Recover your existing Subverse root identity and encrypted Vault streams onto this device."
                            )
                            .size(12)
                            .color(p.text_muted),
                        ]
                        .spacing(4),
                    )
                    .padding(14)
                    .width(Length::Fill)
                    .style(subtle_button(dark, false, 10.0))
                    .on_press(OnboardingAction::ChooseRestore),
                    button(
                        column![
                            text("📱 Pair with Existing Device (QR)").size(15),
                            text(
                                "Link this device directly from an already signed-in phone or laptop via QR pairing (no cold paper seed required)."
                            )
                            .size(12)
                            .color(p.text_muted),
                        ]
                        .spacing(4),
                    )
                    .padding(14)
                    .width(Length::Fill)
                    .style(subtle_button(dark, false, 10.0))
                    .on_press(OnboardingAction::ChoosePairDevice),
                ]
                .spacing(10),
            ]
            .spacing(14)
            .into(),

            WelcomeChoice::CollectingEntropy => {
                let collected = ui.status.entropy_events;
                let target = ui.status.entropy_target.max(1);
                let pct = ((collected as f32 / target as f32) * 100.0).min(100.0) as u32;

                let swirl_pad = mouse_area(
                    container(
                        column![
                            text("🎲 Entropy Mixing Pad")
                                .size(15)
                                .color(p.accent),
                            text(
                                "Move your mouse randomly across this box and mash random keys on your keyboard. \
                                 Nanosecond timing jitter is mixed via HKDF-SHA256 with dual OS CSPRNG sources."
                            )
                            .size(12)
                            .color(p.text_muted),
                            text(format!(
                                "Progress: {collected} / {target} entropy events ({pct}%)"
                            ))
                            .size(13)
                            .font(Font::MONOSPACE)
                            .color(if ui.status.entropy_ready { p.ok } else { p.text_primary }),
                        ]
                        .spacing(8),
                    )
                    .padding(22)
                    .width(Length::Fill)
                    .style(chip_box(dark, 10.0)),
                )
                .on_move(|_| OnboardingAction::EntropySwirl);

                let mut actions = row![
                    button(text("← Back").size(13))
                        .padding([7, 14])
                        .style(subtle_button(dark, false, 8.0))
                        .on_press(OnboardingAction::BackToLanding),
                    horizontal_space(),
                ]
                .align_y(Alignment::Center);

                let gen_btn = button(text("Generate 12-Word Master Key →").size(13))
                    .padding([8, 16])
                    .style(primary_button(dark, 8.0));
                actions = actions.push(if ui.status.entropy_ready {
                    gen_btn.on_press(OnboardingAction::GenerateSeed)
                } else {
                    gen_btn
                });

                column![
                    text("Step 1 of 3 · Gather True Randomness")
                        .size(20)
                        .color(p.text_primary),
                    swirl_pad,
                    actions,
                ]
                .spacing(14)
                .into()
            }

            WelcomeChoice::RestoringMnemonic => {
                let mut chip_row = row![].spacing(6).align_y(Alignment::Center);
                for w in &ui.restore_suggestions {
                    chip_row = chip_row.push(
                        button(text(w.as_str()).size(12).font(Font::MONOSPACE))
                            .padding([4, 9])
                            .style(subtle_button(dark, false, 6.0))
                            .on_press(OnboardingAction::ApplySuggestedWord(w.clone())),
                    );
                }

                let mut col = column![
                    text("Restore 12-Word Recovery Phrase")
                        .size(20)
                        .color(p.text_primary),
                    text(
                        "Enter your 12 BIP-39 words separated by spaces. Your master root key will sign a \
                         fresh delegated device key for this workbench and then wipe itself from RAM and disk."
                    )
                    .size(12)
                    .color(p.text_muted),
                    text_input(
                        "abandon ability able about above absent ...",
                        &ui.restore_phrase
                    )
                    .size(14)
                    .font(Font::MONOSPACE)
                    .on_input(OnboardingAction::RestorePhraseChanged),
                ]
                .spacing(10);

                if !ui.restore_suggestions.is_empty() {
                    col = col.push(chip_row);
                }

                col = col.push(
                    text_input(
                        "Optional BIP-39 passphrase (leave empty if none)",
                        &ui.restore_passphrase,
                    )
                    .size(12)
                    .on_input(OnboardingAction::RestorePassphraseChanged),
                );
                col = col.push(
                    row![
                        button(text("← Back").size(13))
                            .padding([7, 14])
                            .style(subtle_button(dark, false, 8.0))
                            .on_press(OnboardingAction::BackToLanding),
                        horizontal_space(),
                        button(text("Restore Subverse Identity →").size(13))
                            .padding([8, 16])
                            .style(primary_button(dark, 8.0))
                            .on_press(OnboardingAction::SubmitRestore),
                    ]
                    .align_y(Alignment::Center),
                );
                col.into()
            }

            WelcomeChoice::PairingNewDevice => {
                let mut col = column![
                    text("Pair with an Existing Subverse Device")
                        .size(20)
                        .color(p.text_primary),
                ]
                .spacing(12);

                match &ui.pair_stage {
                    PairDeviceStage::WaitingForExistingDevice { qr_payload, .. } => {
                        col = col.push(
                            text(
                                "Scan this QR code (or paste the `subverse:pair1:...` URI) on your signed-in Subverse device."
                            )
                            .size(12)
                            .color(p.text_muted),
                        );
                        if let Some((_, ref handle)) = ui.pair_qr_image {
                            col = col.push(
                                container(
                                    iced_image(handle.clone())
                                        .width(Length::Fixed(220.0))
                                        .height(Length::Fixed(220.0))
                                        .content_fit(ContentFit::Contain),
                                )
                                .padding(8)
                                .style(panel_box(false)),
                            );
                        }
                        col = col.push(
                            row![
                                text_input("Pair URI", qr_payload)
                                    .size(11)
                                    .font(Font::MONOSPACE)
                                    .width(Length::Fill),
                                button(text("Copy URI").size(12))
                                    .padding([6, 12])
                                    .style(subtle_button(dark, false, 6.0))
                                    .on_press(OnboardingAction::CopyPairQrPayload(
                                        qr_payload.clone()
                                    )),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center),
                        );
                    }
                    PairDeviceStage::Confirming {
                        peer_device_name,
                        sas_emoji,
                        sas_code,
                        ..
                    } => {
                        col = col.push(
                            text(format!(
                                "Verify this code matches {peer_device_name} and tap Approve on that device:"
                            ))
                            .size(13)
                            .color(p.text_primary),
                        );
                        col = col.push(
                            container(
                                row![
                                    text(sas_emoji.as_str()).size(26).font(EMOJI_FONT),
                                    selectable_text(format!("SAS: {sas_code}"))
                                        .size(20)
                                        .font(Font::MONOSPACE)
                                        .color(p.accent),
                                ]
                                .spacing(14)
                                .align_y(Alignment::Center),
                            )
                            .padding([10, 16])
                            .width(Length::Fill)
                            .style(chip_box(dark, 8.0)),
                        );
                    }
                    PairDeviceStage::Failed { message } => {
                        col = col.push(
                            selectable_text(format!("Pairing failed: {message}"))
                                .size(13)
                                .color(p.danger),
                        );
                    }
                    _ => {
                        col = col.push(
                            text("⏳ Starting secure X25519 + delegation handshake…")
                                .size(13)
                                .color(p.accent),
                        );
                    }
                }

                col = col.push(
                    row![
                        button(text("← Back").size(13))
                            .padding([7, 14])
                            .style(subtle_button(dark, false, 8.0))
                            .on_press(OnboardingAction::BackToLanding),
                        horizontal_space(),
                        button(text("↻ New QR").size(12))
                            .padding([7, 14])
                            .style(subtle_button(dark, false, 8.0))
                            .on_press(OnboardingAction::ChoosePairDevice),
                    ]
                    .align_y(Alignment::Center),
                );
                col.into()
            }
        },

        OnboardingStage::AwaitingBackup {
            words,
            quiz_index_a,
            quiz_index_b,
        } => {
            if !ui.backup_quiz_step {
                let mut grid = column![].spacing(6);
                for (row_idx, chunk) in words.chunks(3).enumerate() {
                    let mut r = row![].spacing(8);
                    for (col_idx, w) in chunk.iter().enumerate() {
                        let num = row_idx * 3 + col_idx + 1;
                        r = r.push(
                            container(
                                row![
                                    text(format!("{num:>2}."))
                                        .size(12)
                                        .font(Font::MONOSPACE)
                                        .color(p.text_muted),
                                    text(w.as_str())
                                        .size(14)
                                        .font(Font::MONOSPACE)
                                        .color(p.accent),
                                ]
                                .spacing(6)
                                .align_y(Alignment::Center),
                            )
                            .padding([7, 10])
                            .width(Length::FillPortion(1))
                            .style(chip_box(dark, 7.0)),
                        );
                    }
                    grid = grid.push(r);
                }

                column![
                    text("Step 2 of 3 · Write Down Your 12-Word Key")
                        .size(20)
                        .color(p.text_primary),
                    container(
                        text(
                            "⚠️ Write these 12 words on a physical piece of paper in exact order. \
                             These words are the keys to your Subverse kingdom and all your encrypted Vault data. \
                             On the next screen these words will be hidden to test your written backup, and your master root key will be permanently wiped from this device."
                        )
                        .size(12)
                        .color(p.warn),
                    )
                    .padding(10)
                    .width(Length::Fill)
                    .style(chip_box(dark, 8.0)),
                    grid,
                    row![
                        horizontal_space(),
                        button(text("OK, I've Written Them Down →").size(13))
                            .padding([8, 16])
                            .style(primary_button(dark, 8.0))
                            .on_press(OnboardingAction::ProceedToBackupQuiz),
                    ],
                ]
                .spacing(12)
                .into()
            } else {
                let mut controls = row![
                    button(text("← Go Back & View 12 Words").size(12))
                        .padding([7, 12])
                        .style(subtle_button(dark, false, 8.0))
                        .on_press(OnboardingAction::BackToBackupWords),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                if !ui.backup_quiz_failed {
                    controls = controls.push(
                        button(text("Didn't write them down?").size(12))
                            .padding([7, 12])
                            .style(subtle_button(dark, false, 8.0))
                            .on_press(OnboardingAction::RevealBackupRiskEscape),
                    );
                }
                controls = controls.push(horizontal_space());
                controls = controls.push(
                    button(text("Verify Backup & Wipe Root Key →").size(13))
                        .padding([8, 16])
                        .style(primary_button(dark, 8.0))
                        .on_press(OnboardingAction::ConfirmBackup),
                );

                let mut col = column![
                    text("Step 2 of 3 · Verify Your Paper Backup")
                        .size(20)
                        .color(p.text_primary),
                    text("Your 12 words are hidden. Enter these two words from your written backup:")
                        .size(13)
                        .color(p.text_muted),
                    row![
                        text_input(
                            &format!("Word #{}", quiz_index_a + 1),
                            &ui.quiz_word_a,
                        )
                        .size(13)
                        .font(Font::MONOSPACE)
                        .on_input(OnboardingAction::QuizWordAChanged)
                        .width(Length::FillPortion(1)),
                        text_input(
                            &format!("Word #{}", quiz_index_b + 1),
                            &ui.quiz_word_b,
                        )
                        .size(13)
                        .font(Font::MONOSPACE)
                        .on_input(OnboardingAction::QuizWordBChanged)
                        .width(Length::FillPortion(1)),
                    ]
                    .spacing(10),
                    controls,
                ]
                .spacing(12);

                if ui.backup_quiz_failed {
                    let mut skip_btn = button(text("Continue Without Backup →").size(12))
                        .padding([7, 14])
                        .style(primary_button(dark, 8.0));
                    if ui.accept_lost_key_risk {
                        skip_btn = skip_btn.on_press(OnboardingAction::SkipBackupAcceptingRisk);
                    }

                    let risk_box = container(
                        column![
                            text(
                                "⚠️ Caught without a matching paper backup! If you did not write down all 12 words, \
                                 losing, wiping, or breaking this device means losing your Subverse identity and encrypted data \
                                 forever and having to start over from scratch."
                            )
                            .size(12)
                            .color(p.warn),
                            checkbox(
                                "I accept that losing my keys means starting over — my identity and data cannot be recovered",
                                ui.accept_lost_key_risk,
                            )
                            .size(14)
                            .text_size(12)
                            .on_toggle(OnboardingAction::AcceptLostKeyRiskToggled),
                            row![
                                button(text("← Go Back & View 12 Words").size(12))
                                    .padding([7, 12])
                                    .style(subtle_button(dark, false, 8.0))
                                    .on_press(OnboardingAction::BackToBackupWords),
                                horizontal_space(),
                                skip_btn,
                            ]
                            .align_y(Alignment::Center),
                        ]
                        .spacing(8),
                    )
                    .padding(12)
                    .width(Length::Fill)
                    .style(chip_box(dark, 8.0));

                    col = col.push(risk_box);
                }

                col.into()
            }
        }

        OnboardingStage::AwaitingProfile { root_address } => render_profile_form_body(
            ui,
            Some(root_address.as_str()),
            false,
            "Step 3 of 3 · Public Profile Stream",
            "Choose what goes into your public profile stream. Sensitive contact fields \
             default to unchecked so they stay off your public stream unless you opt in.",
            "Seal Public Profile & Enter Subverse →",
            false,
            dark,
        ),

        OnboardingStage::Ready => text("Ready").size(14).into(),
    };

    let mut outer = column![card_body].spacing(10);
    if let Some(ref err) = ui.error {
        outer = outer.push(
            container(selectable_text(err.as_str()).size(12).color(p.danger))
                .padding([8, 10])
                .width(Length::Fill)
                .style(chip_box(dark, 6.0)),
        );
    }

    let modal = container(scrollable(outer))
        .padding(24)
        .max_width(640.0)
        .style(card_box(dark, true, 14.0));

    container(modal)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(move |_theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.02, 0.03, 0.06, 0.88))),
            ..Default::default()
        })
        .into()
}

pub fn view_qr_intro_modal<'a>(
    ui: &'a OnboardingUiState,
    dark: bool,
) -> Element<'a, OnboardingAction> {
    let p = Palette::for_theme(dark);

    let header = row![
        text("🤝 In-Person Introduction").size(17).color(p.text_primary),
        horizontal_space(),
        button(text("✕ Cancel").size(12))
            .padding([4, 10])
            .style(subtle_button(dark, false, 6.0))
            .on_press(OnboardingAction::CloseQrModal),
    ]
    .align_y(Alignment::Center);

    let body: Element<'a, OnboardingAction> = match &ui.qr_stage {
        QrIntroStage::WaitingForScan { qr_payload, .. } => {
            let mut col = column![
                text(
                    "Either let the other person scan this QR code with their Subverse camera, \
                     OR paste their `subverse:intro1:...` code below. Only ONE scan is needed!"
                )
                .size(12)
                .color(p.text_muted),
            ]
            .spacing(10)
            .align_x(Alignment::Center);

            if let Some((_, ref handle)) = ui.qr_image {
                col = col.push(
                    container(
                        iced_image(handle.clone())
                            .width(Length::Fixed(240.0))
                            .height(Length::Fixed(240.0))
                            .content_fit(ContentFit::Contain),
                    )
                    .padding(8)
                    .style(panel_box(false)),
                );
            }

            col = col.push(
                row![
                    text_input("QR URI", qr_payload)
                        .size(11)
                        .font(Font::MONOSPACE)
                        .width(Length::Fill),
                    button(text("Copy URI").size(12))
                        .padding([6, 12])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(OnboardingAction::CopyQrPayload(qr_payload.clone())),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
            col = col.push(horizontal_rule(1));
            col = col.push(
                row![
                    text_input(
                        "Or paste someone else's subverse:intro1:... URI here",
                        &ui.scan_uri_input,
                    )
                    .size(12)
                    .font(Font::MONOSPACE)
                    .on_input(OnboardingAction::ScanUriChanged)
                    .on_submit(OnboardingAction::SubmitScannedQr)
                    .width(Length::Fill),
                    button(text("Connect QR →").size(12))
                        .padding([6, 14])
                        .style(primary_button(dark, 6.0))
                        .on_press(OnboardingAction::SubmitScannedQr),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
            col.into()
        }

        QrIntroStage::Connecting { .. } => column![
            text("⏳ Performing mutual X25519 + delegated-auth handshake…")
                .size(14)
                .color(p.accent),
            text("Verifying single-use QR secret over LAN / Relay…")
                .size(12)
                .color(p.text_muted),
        ]
        .spacing(8)
        .into(),

        QrIntroStage::Confirming {
            session_id,
            peer_address,
            sas_emoji,
            sas_code,
            ..
        } => column![
            text("Verify Short Authentication Code")
                .size(15)
                .color(p.text_primary),
            container(
                row![
                    text(sas_emoji.as_str()).size(26).font(EMOJI_FONT),
                    selectable_text(format!("Code: {sas_code}"))
                        .size(20)
                        .font(Font::MONOSPACE)
                        .color(p.accent),
                ]
                .spacing(14)
                .align_y(Alignment::Center),
            )
            .padding([10, 16])
            .width(Length::Fill)
            .style(chip_box(dark, 8.0)),
            row![
                visual_hash_badge(
                    peer_address,
                    "Peer Root ID",
                    38.0,
                    dark,
                    OnboardingAction::IdBadge
                ),
                column![
                    text("Peer Identity").size(12).color(p.text_primary),
                    text("Click to copy · Hold or right-click to inspect ID")
                        .size(11)
                        .color(p.text_muted),
                ]
                .spacing(1),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            text_input("Local Name for Contact", &ui.qr_confirm_name)
                .size(13)
                .on_input(OnboardingAction::QrConfirmNameChanged),
            column![
                text("Allow this contact to introduce me to others")
                    .size(12)
                    .color(p.text_muted),
                view_intro_policy_picker(
                    ui.qr_intro_policy,
                    dark,
                    false,
                    OnboardingAction::QrIntroPolicyChanged,
                ),
            ]
            .spacing(5),
            row![
                horizontal_space(),
                button(text("✓ Confirm & Add to Trust Graph").size(13))
                    .padding([8, 16])
                    .style(primary_button(dark, 8.0))
                    .on_press(OnboardingAction::ConfirmQrIntro(session_id.clone())),
            ],
        ]
        .spacing(10)
        .into(),

        QrIntroStage::Failed { message } => column![
            text(format!("Introduction failed: {message}"))
                .size(13)
                .color(p.danger),
        ]
        .spacing(8)
        .into(),

        _ => text("Starting QR session…").size(13).into(),
    };

    let mut outer = column![header, horizontal_rule(1)].spacing(10);
    if matches!(
        ui.qr_stage,
        QrIntroStage::WaitingForScan { .. } | QrIntroStage::Failed { .. } | QrIntroStage::Idle
    ) {
        let mut chip_els: Vec<Element<'a, OnboardingAction>> = Vec::new();
        for persona in ui
            .qr_personas
            .iter()
            .filter(|per| !per.is_anonymous || per.is_active)
        {
            let selected = matches!(
                &ui.qr_identity_choice,
                IntroIdentityChoice::Existing { root_address } if root_address == &persona.root_address
            );
            let lbl = if persona.is_anonymous {
                format!("🕶️ {}", persona.display_name)
            } else {
                format!("{} {}", persona.avatar_glyph, persona.display_name)
            };
            let base = button(text(lbl).size(11)).padding([4, 9]);
            let btn = if selected {
                base.style(primary_button(dark, 6.0))
            } else {
                base.style(subtle_button(dark, false, 6.0))
            }
            .on_press(OnboardingAction::QrSelectExistingPersona(
                persona.root_address.clone(),
            ));
            chip_els.push(btn.into());
        }
        let fresh_sel = matches!(ui.qr_identity_choice, IntroIdentityChoice::FreshAnonymous);
        let fresh_base = button(text("🕶️ Fresh Anonymous").size(11)).padding([4, 9]);
        let fresh_btn = if fresh_sel {
            fresh_base.style(primary_button(dark, 6.0))
        } else {
            fresh_base.style(subtle_button(dark, false, 6.0))
        }
        .on_press(OnboardingAction::QrSelectFreshAnon);
        chip_els.push(fresh_btn.into());
        let new_named_sel = matches!(ui.qr_identity_choice, IntroIdentityChoice::NewNamed { .. });
        let new_named_base = button(text("+ New Persona").size(11)).padding([4, 9]);
        let new_named_btn = if new_named_sel {
            new_named_base.style(primary_button(dark, 6.0))
        } else {
            new_named_base.style(subtle_button(dark, false, 6.0))
        }
        .on_press(OnboardingAction::QrSelectNewNamedMode);
        chip_els.push(new_named_btn.into());
        let mut picker_col = column![
            text("Introduce myself as:").size(12).color(p.text_muted),
            Row::with_children(chip_els)
                .spacing(6)
                .align_y(Alignment::Center)
                .wrap(),
        ]
        .spacing(6);
        if new_named_sel {
            picker_col = picker_col.push(
                row![
                    text_input("🙂", &ui.qr_new_persona_glyph)
                        .size(12)
                        .width(Length::Fixed(48.0))
                        .on_input(OnboardingAction::QrNewPersonaGlyphChanged),
                    text_input("New persona name…", &ui.qr_new_persona_name)
                        .size(12)
                        .width(Length::Fill)
                        .on_input(OnboardingAction::QrNewPersonaNameChanged)
                        .on_submit(OnboardingAction::QrCreateAndSelectNewNamed),
                    button(text("Mint & Refresh QR").size(11))
                        .padding([5, 10])
                        .style(primary_button(dark, 6.0))
                        .on_press(OnboardingAction::QrCreateAndSelectNewNamed),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }
        outer = outer.push(picker_col).push(horizontal_rule(1));
    }
    outer = outer.push(body);
    if let Some(ref err) = ui.qr_error {
        outer = outer.push(selectable_text(err.as_str()).size(12).color(p.danger));
    }

    container(
        container(outer)
            .padding(20)
            .max_width(520.0)
            .style(card_box(dark, true, 12.0)),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(move |_theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.78))),
        ..Default::default()
    })
    .into()
}

pub fn view_intro_policy_picker<'a, M: Clone + 'a>(
    current: IntroPolicy,
    dark: bool,
    compact: bool,
    on_select: impl Fn(IntroPolicy) -> M + 'a,
) -> Element<'a, M> {
    let p = Palette::for_theme(dark);
    let pad = if compact { [3, 8] } else { [5, 11] };
    let font_sz = if compact { 11 } else { 12 };

    let mk_btn = |policy: IntroPolicy, label: &'a str| {
        let selected = current == policy;
        let btn = button(text(label).size(font_sz))
            .padding(pad)
            .on_press(on_select(policy));
        if selected {
            btn.style(primary_button(dark, 6.0))
        } else {
            btn.style(subtle_button(dark, false, 6.0))
        }
    };

    let buttons = row![
        mk_btn(IntroPolicy::Off, "Off"),
        mk_btn(IntroPolicy::Ask, "Ask"),
        mk_btn(IntroPolicy::Auto, "Auto"),
    ]
    .spacing(4)
    .align_y(Alignment::Center);

    if compact {
        buttons.into()
    } else {
        let caption = match current {
            IntroPolicy::Off => "Block incoming introductions from this contact",
            IntroPolicy::Ask => "Ask before adding introduced contacts",
            IntroPolicy::Auto => "Automatically add introduced contacts (set to Off transitively)",
        };
        column![buttons, text(caption).size(11).color(p.text_muted)]
            .spacing(4)
            .into()
    }
}

pub fn view_online_accept_modal<'a>(
    pending: &'a PendingOnlineAccept,
    dark: bool,
) -> Element<'a, OnboardingAction> {
    let p = Palette::for_theme(dark);

    let mut card_col = column![
        row![
            text(format!(
                "🔗 Introduction from {}",
                pending.introducer_name
            ))
            .size(16)
            .color(p.text_primary),
            horizontal_space(),
            button(text("✕ Cancel").size(12))
                .padding([4, 9])
                .style(subtle_button(dark, false, 6.0))
                .on_press(OnboardingAction::CancelOnlineIntro),
        ]
        .align_y(Alignment::Center),
        horizontal_rule(1),
        row![
            visual_hash_badge(
                &pending.subject_address,
                "Subject Root ID",
                38.0,
                dark,
                OnboardingAction::IdBadge
            ),
            column![
                text(pending.local_name.as_str())
                    .size(13)
                    .color(p.text_primary),
                text("Click to copy · Hold or right-click to inspect ID")
                    .size(11)
                    .color(p.text_muted),
            ]
            .spacing(1),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    ]
    .spacing(10);

    if let Some(ref note) = pending.note {
        card_col = card_col.push(
            container(text(format!("\"{note}\"")).size(12).color(p.text_muted))
                .padding([6, 10])
                .width(Length::Fill)
                .style(chip_box(dark, 7.0)),
        );
    }

    card_col = card_col
        .push(
            text_input("Local Name for Contact", &pending.local_name)
                .size(13)
                .on_input(OnboardingAction::OnlineLocalNameChanged),
        )
        .push(
            column![
                text("Allow this contact to introduce me to others")
                    .size(12)
                    .color(p.text_muted),
                view_intro_policy_picker(
                    pending.intro_policy,
                    dark,
                    false,
                    OnboardingAction::OnlineIntroPolicyChanged,
                ),
            ]
            .spacing(5),
        )
        .push(row![
            horizontal_space(),
            button(text("✓ Accept Introduction").size(13))
                .padding([8, 16])
                .style(primary_button(dark, 8.0))
                .on_press(OnboardingAction::ConfirmOnlineIntro),
        ]);

    let card = container(card_col)
        .padding(20)
        .max_width(480.0)
        .style(card_box(dark, true, 12.0));

    container(card)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(move |_theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.78))),
            ..Default::default()
        })
        .into()
}

pub fn view_broker_intro_modal<'a>(
    state: &'a BrokerIntroModalState,
    contacts: &'a [ContactProvenance],
    dark: bool,
) -> Element<'a, OnboardingAction> {
    let p = Palette::for_theme(dark);

    let header = row![
        text("🔗 Introduce Two Contacts")
            .size(16)
            .color(p.text_primary),
        horizontal_space(),
        button(text("✕ Close").size(12))
            .padding([4, 9])
            .style(subtle_button(dark, false, 6.0))
            .on_press(OnboardingAction::CloseBrokerIntroModal),
    ]
    .align_y(Alignment::Center);

    let mut col = column![header, horizontal_rule(1)].spacing(10);

    if contacts.len() < 2 {
        col = col.push(
            text("Add at least two trusted contacts first to introduce them.")
                .size(13)
                .color(p.text_muted),
        );
    } else {
        let mk_picker = |label: &'a str,
                         selected_addr: &'a Option<String>,
                         other_addr: &'a Option<String>,
                         on_pick: fn(String) -> OnboardingAction| {
            let mut list = column![text(label).size(12).color(p.text_muted)].spacing(6);
            for c in contacts {
                let is_selected = selected_addr.as_deref() == Some(c.address.as_str());
                let is_other = other_addr.as_deref() == Some(c.address.as_str());
                let title = if c.local_name.trim().is_empty() {
                    c.display_name.as_str()
                } else {
                    c.local_name.as_str()
                };
                let btn = button(
                    row![
                        crate::visual_hash::visual_hash_avatar(&c.address, 22.0),
                        text(title).size(12).color(if is_other {
                            p.text_muted
                        } else {
                            p.text_primary
                        }),
                        horizontal_space(),
                        if is_selected {
                            text("✓ Selected").size(11).color(p.accent)
                        } else if is_other {
                            text("Picked on other side").size(10).color(p.text_muted)
                        } else {
                            text("Select").size(11).color(p.text_muted)
                        },
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .width(Length::Fill)
                .style(subtle_button(dark, is_selected, 7.0));
                list = list.push(if is_other {
                    btn
                } else {
                    btn.on_press(on_pick(c.address.clone()))
                });
            }
            container(scrollable(list).height(Length::Fixed(160.0)))
                .padding(8)
                .width(Length::FillPortion(1))
                .style(chip_box(dark, 8.0))
        };

        col = col.push(
            row![
                mk_picker(
                    "First Contact",
                    &state.party_a_address,
                    &state.party_b_address,
                    OnboardingAction::BrokerSelectPartyA,
                ),
                mk_picker(
                    "Second Contact",
                    &state.party_b_address,
                    &state.party_a_address,
                    OnboardingAction::BrokerSelectPartyB,
                ),
            ]
            .spacing(10),
        );

        col = col.push(
            text_input(
                "Optional note (e.g. how they know each other)…",
                &state.note,
            )
            .size(13)
            .on_input(OnboardingAction::BrokerNoteChanged),
        );

        if let Some(ref err) = state.error {
            col = col.push(selectable_text(err.as_str()).size(12).color(p.danger));
        }

        let ready = matches!(
            (&state.party_a_address, &state.party_b_address),
            (Some(a), Some(b)) if a != b
        );
        let send_btn = button(text("🔗 Send Introductions").size(13))
            .padding([8, 16])
            .style(primary_button(dark, 8.0));
        let send_btn = if ready {
            send_btn.on_press(OnboardingAction::SubmitBrokerIntro)
        } else {
            send_btn
        };
        col = col.push(row![horizontal_space(), send_btn]);
    }

    let card = container(col)
        .padding(20)
        .max_width(580.0)
        .style(card_box(dark, true, 12.0));

    container(card)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(move |_theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.78))),
            ..Default::default()
        })
        .into()
}

pub fn view_link_device_modal<'a>(
    ui: &'a OnboardingUiState,
    dark: bool,
) -> Element<'a, OnboardingAction> {
    let p = Palette::for_theme(dark);

    let header = row![
        text("🔗 Link New Device").size(17).color(p.text_primary),
        horizontal_space(),
        button(text("✕ Cancel").size(12))
            .padding([4, 10])
            .style(subtle_button(dark, false, 6.0))
            .on_press(OnboardingAction::CloseLinkDeviceModal),
    ]
    .align_y(Alignment::Center);

    let body: Element<'a, OnboardingAction> = match &ui.pair_stage {
        PairDeviceStage::Confirming {
            session_id,
            peer_device_name,
            sas_emoji,
            sas_code,
            is_authorizer: true,
        } => column![
            text(format!(
                "Confirm SAS matches on {peer_device_name} before granting hot device delegation:"
            ))
            .size(13)
            .color(p.text_primary),
            container(
                row![
                    text(sas_emoji.as_str()).size(26).font(EMOJI_FONT),
                    selectable_text(format!("Code: {sas_code}"))
                        .size(20)
                        .font(Font::MONOSPACE)
                        .color(p.accent),
                ]
                .spacing(14)
                .align_y(Alignment::Center),
            )
            .padding([10, 16])
            .width(Length::Fill)
            .style(chip_box(dark, 8.0)),
            row![
                horizontal_space(),
                button(text("✓ Approve Device Delegation").size(13))
                    .padding([8, 16])
                    .style(primary_button(dark, 8.0))
                    .on_press(OnboardingAction::ConfirmDevicePair(session_id.clone())),
            ],
        ]
        .spacing(10)
        .into(),

        _ => column![
            text(
                "Paste the `subverse:pair1:...` pairing URI shown on the new device. Neither your cold seed nor this device's private key leaves your machine."
            )
            .size(12)
            .color(p.text_muted),
            row![
                text_input("subverse:pair1:...", &ui.pair_uri_input)
                    .size(12)
                    .font(Font::MONOSPACE)
                    .on_input(OnboardingAction::PairUriChanged)
                    .on_submit(OnboardingAction::SubmitPairUri)
                    .width(Length::Fill),
                button(text("Verify URI →").size(12))
                    .padding([6, 14])
                    .style(primary_button(dark, 6.0))
                    .on_press(OnboardingAction::SubmitPairUri),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(10)
        .into(),
    };

    let mut outer = column![header, horizontal_rule(1), body].spacing(10);
    if let Some(ref err) = ui.pair_error {
        outer = outer.push(selectable_text(err.as_str()).size(12).color(p.danger));
    }

    container(
        container(outer)
            .padding(20)
            .max_width(520.0)
            .style(card_box(dark, true, 12.0)),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(move |_theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.78))),
        ..Default::default()
    })
    .into()
}

pub fn view_upgrade_delegation_modal<'a>(
    ui: &'a OnboardingUiState,
    info: &'a DeviceDelegationInfo,
    dark: bool,
) -> Element<'a, OnboardingAction> {
    let p = Palette::for_theme(dark);

    let (modal_title, modal_desc) = if !info.supports_chain_delegation {
        (
            "🔑 Upgrade Legacy Key for Multi-Device",
            "This device uses a legacy 1-hop key that cannot delegate to other devices yet. Enter your 12-word recovery phrase once to upgrade it in place (your address and streams stay the same)."
                .to_string(),
        )
    } else {
        (
            "🛡️ Upgrade to 1-Hop Direct Delegation",
            format!(
                "Current path depth: {}-hop chained. Enter your 12-word recovery phrase once to sign a direct 1-hop root delegation without changing any existing streams.",
                info.hop_depth
            ),
        )
    };

    let header = row![
        text(modal_title)
            .size(16)
            .color(p.text_primary),
        horizontal_space(),
        button(text("✕ Cancel").size(12))
            .padding([4, 10])
            .style(subtle_button(dark, false, 6.0))
            .on_press(OnboardingAction::CloseUpgradeModal),
    ]
    .align_y(Alignment::Center);

    let mut col = column![
        header,
        horizontal_rule(1),
        text(modal_desc)
        .size(12)
        .color(p.text_muted),
        text_input(
            "12 BIP-39 recovery words separated by spaces",
            &ui.upgrade_phrase,
        )
        .size(13)
        .font(Font::MONOSPACE)
        .on_input(OnboardingAction::UpgradePhraseChanged),
        text_input(
            "Optional BIP-39 passphrase (leave empty if none)",
            &ui.upgrade_passphrase,
        )
        .size(12)
        .on_input(OnboardingAction::UpgradePassphraseChanged),
        row![
            horizontal_space(),
            button(text("Upgrade Now →").size(13))
                .padding([8, 16])
                .style(primary_button(dark, 8.0))
                .on_press(OnboardingAction::SubmitUpgradeDelegation),
        ],
    ]
    .spacing(10);

    if let Some(ref err) = ui.upgrade_error {
        col = col.push(selectable_text(err.as_str()).size(12).color(p.danger));
    }

    container(
        container(col)
            .padding(20)
            .max_width(520.0)
            .style(card_box(dark, true, 12.0)),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .align_x(Alignment::Center)
    .align_y(Alignment::Center)
    .style(move |_theme| container::Style {
        background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.78))),
        ..Default::default()
    })
    .into()
}

#[allow(clippy::too_many_arguments)]
fn render_profile_form_body<'a>(
    ui: &'a OnboardingUiState,
    root_address_opt: Option<&'a str>,
    show_glyph_input: bool,
    title: &'a str,
    subtitle: &'a str,
    cta_label: &'a str,
    show_cancel: bool,
    dark: bool,
) -> Element<'a, OnboardingAction> {
    let p = Palette::for_theme(dark);

    let mut fields_col = column![].spacing(6);
    for (idx, f) in ui.profile_fields.iter().enumerate() {
        fields_col = fields_col.push(
            row![
                container(
                    text(f.label.as_str())
                        .size(12)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted)
                )
                .width(Length::Fixed(96.0)),
                text_input(&format!("{} (optional)", f.label), &f.value)
                    .size(13)
                    .on_input(move |v| OnboardingAction::FieldValueChanged(idx, v))
                    .width(Length::Fill),
                checkbox("Public", f.publish_public)
                    .size(14)
                    .text_size(12)
                    .on_toggle(move |b| OnboardingAction::FieldPublicToggled(idx, b)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }

    let mut avatar_row = row![
        button(text("📷 Choose Photo…").size(12))
            .padding([5, 10])
            .style(subtle_button(dark, false, 6.0))
            .on_press(OnboardingAction::PickAvatarFile),
        button(text("📇 Import vCard (.vcf)…").size(12))
            .padding([5, 10])
            .style(subtle_button(dark, false, 6.0))
            .on_press(OnboardingAction::PickVcardFile),
    ]
    .spacing(8)
    .align_y(Alignment::Center);

    if let Some(ref handle) = ui.avatar_preview {
        avatar_row = avatar_row.push(
            iced_image(handle.clone())
                .width(Length::Fixed(38.0))
                .height(Length::Fixed(38.0))
                .content_fit(ContentFit::Cover),
        );
        avatar_row = avatar_row.push(
            button(text("✕ Remove").size(11))
                .padding([3, 7])
                .style(subtle_button(dark, false, 5.0))
                .on_press(OnboardingAction::ClearAvatar),
        );
    }

    let header_row = if show_cancel {
        row![
            text(title).size(20).color(p.text_primary),
            horizontal_space(),
            button(text("✕ Cancel").size(12))
                .padding([4, 10])
                .style(subtle_button(dark, false, 6.0))
                .on_press(OnboardingAction::CloseProfileModal),
        ]
        .align_y(Alignment::Center)
    } else {
        row![text(title).size(20).color(p.text_primary)]
    };

    let mut col = column![header_row].spacing(10);

    if let Some(root_address) = root_address_opt {
        col = col.push(
            row![
                visual_hash_badge(
                    root_address,
                    "Root Identity",
                    36.0,
                    dark,
                    OnboardingAction::IdBadge
                ),
                column![
                    text("Your Identity Badge").size(12).color(p.text_primary),
                    text("Click to copy Root ID · Hold or right-click to inspect")
                        .size(11)
                        .color(p.text_muted),
                ]
                .spacing(1),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        );
    }

    let mut identity_row = row![].spacing(8).align_y(Alignment::Center);
    if show_glyph_input {
        identity_row = identity_row.push(
            text_input("🙂", &ui.profile_avatar_glyph)
                .size(14)
                .width(Length::Fixed(52.0))
                .on_input(OnboardingAction::ProfileGlyphChanged),
        );
    }
    identity_row = identity_row
        .push(
            text_input("Display Name (public)", &ui.profile_display_name)
                .size(14)
                .on_input(OnboardingAction::DisplayNameChanged)
                .width(Length::FillPortion(1)),
        )
        .push(
            text_input("Short bio / note (optional, public)", &ui.profile_bio)
                .size(13)
                .on_input(OnboardingAction::BioChanged)
                .width(Length::FillPortion(1)),
        );

    let mut footer_row = row![horizontal_space()].spacing(8).align_y(Alignment::Center);
    if show_cancel {
        footer_row = footer_row.push(
            button(text("✕ Cancel").size(12))
                .padding([8, 14])
                .style(subtle_button(dark, false, 8.0))
                .on_press(OnboardingAction::CloseProfileModal),
        );
    }
    footer_row = footer_row.push(
        button(text(cta_label).size(13))
            .padding([8, 16])
            .style(primary_button(dark, 8.0))
            .on_press(OnboardingAction::CompleteProfile),
    );

    col = col
        .push(text(subtitle).size(12).color(p.text_muted))
        .push(avatar_row)
        .push(identity_row)
        .push(fields_col)
        .push(
            row![
                button(text("+ Phone").size(11))
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 5.0))
                    .on_press(OnboardingAction::AddContactField(ProfileFieldKind::Phone)),
                button(text("+ Email").size(11))
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 5.0))
                    .on_press(OnboardingAction::AddContactField(ProfileFieldKind::Email)),
                button(text("+ Org").size(11))
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 5.0))
                    .on_press(OnboardingAction::AddContactField(
                        ProfileFieldKind::Organization
                    )),
                button(text("+ Address").size(11))
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 5.0))
                    .on_press(OnboardingAction::AddContactField(ProfileFieldKind::Address)),
            ]
            .spacing(6),
        )
        .push(horizontal_rule(1))
        .push(
            checkbox(
                "Save shipping address to Private Encrypted Vault only (never public)",
                ui.save_shipping_privately,
            )
            .size(14)
            .text_size(12)
            .on_toggle(OnboardingAction::SaveShippingPrivatelyToggled),
        )
        .push(
            text_input(
                "Private shipping address (stored only in your encrypted Vault)",
                &ui.private_shipping,
            )
            .size(12)
            .on_input(OnboardingAction::PrivateShippingChanged),
        )
        .push(footer_row);

    col.into()
}

pub fn view_persona_profile_modal<'a>(
    ui: &'a OnboardingUiState,
    active_root_address: &'a str,
    dark: bool,
) -> Element<'a, OnboardingAction> {
    let p = Palette::for_theme(dark);
    let (root_opt, title, subtitle, cta_label) = match ui.profile_modal_mode {
        ProfileModalMode::CreateNew => (
            None,
            "New Named Persona · Public Profile Stream",
            "Derives an independent named identity from your drawer key. Sensitive contact fields \
             default to unchecked so they stay off your public stream unless you opt in.",
            "Create Persona & Seal Public Profile →",
        ),
        ProfileModalMode::EditActive => (
            Some(active_root_address),
            "Edit Public Profile Stream",
            "Update what is published on this persona's public profile stream. Only fields checked \
             Public are shared.",
            "Save & Seal Public Profile →",
        ),
    };

    let card_body = render_profile_form_body(
        ui,
        root_opt,
        true,
        title,
        subtitle,
        cta_label,
        true,
        dark,
    );
    let mut outer = column![card_body].spacing(10);
    if let Some(ref err) = ui.error {
        outer = outer.push(
            container(selectable_text(err.as_str()).size(12).color(p.danger))
                .padding([8, 10])
                .width(Length::Fill)
                .style(chip_box(dark, 6.0)),
        );
    }

    let modal = container(scrollable(outer))
        .padding(24)
        .max_width(640.0)
        .style(card_box(dark, true, 14.0));

    container(modal)
        .width(Length::Fill)
        .height(Length::Fill)
        .align_x(Alignment::Center)
        .align_y(Alignment::Center)
        .style(move |_theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.02, 0.03, 0.06, 0.84))),
            ..Default::default()
        })
        .into()
}
