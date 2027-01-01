#[allow(unused_imports)]
use crate::*;
use crate::selectable_text::selectable_text;
#[allow(unused_imports)]
use iced::widget::column;

impl SubverseDesktop {
    pub(crate) fn active_context_id(&self) -> String {
        self.active_weave_id
            .clone()
            .unwrap_or_else(|| "workspace".to_string())
    }

    pub(crate) fn active_weave_summary(&self) -> Option<&WeaveSummary> {
        self.active_weave_id
            .as_ref()
            .and_then(|wid| self.weaves.iter().find(|w| &w.weave_id == wid))
    }

    pub(crate) fn refresh_stack_and_suggestions(&mut self) {
        self.stack = self.node.stack_strip();
        if self.stack.is_empty() {
            self.selected_slot = 0;
            self.inspected_tree = None;
        } else {
            if self.selected_slot as usize >= self.stack.len() {
                self.selected_slot = 0;
            }
            self.inspected_tree = self.node.inspect_slot(self.selected_slot);
        }
        self.refresh_draft_help();
        self.history = self.node.command_history();
        self.active_location_shares = self.node.active_location_shares();
        self.refresh_doc_composer_preview();
        if self.has_visible_map() {
            crate::map_widget::arm_map_convergence();
        }
    }

    pub(crate) fn refresh_draft_help(&mut self) {
        let draft = draft_before_cursor(&self.editor);
        let ctx = self.active_context_id();
        let res = self.node.suggest_words_for_draft(ctx.clone(), draft.clone());
        self.suggested_words = res.words;
        self.word_modules = res.modules;
        self.draft_projected_types = res.draft_projected_types;
        if let Some(ref selected) = self.selected_word_module {
            if !self.word_modules.iter().any(|m| &m.module == selected) {
                self.selected_word_module = None;
            }
        }
        let scan = subverse_core::word_help::tokenize_kcats_draft(&draft);
        if !scan.in_string && !scan.in_comment && !scan.trailing_prefix.is_empty() {
            self.completions =
                self.node
                    .complete_kcats_token(ctx, scan.trailing_prefix, draft);
            self.completion_index = None;
        } else {
            self.completions.clear();
            self.completion_index = None;
        }
    }

    pub(crate) fn focus_editor_task(&self) -> Task<Message> {
        iced::advanced::widget::operate(FocusDescendant::new(
            workbench_editor_container_id().into(),
        ))
    }

    pub(crate) fn accept_completion_str(&mut self, replacement: String) {
        let draft = draft_before_cursor(&self.editor);
        let scan = subverse_core::word_help::tokenize_kcats_draft(&draft);
        if !scan.trailing_prefix.is_empty() {
            let target_len = draft.len().saturating_sub(scan.trailing_prefix.len());
            let max_steps = scan.trailing_prefix.chars().count() + 4;
            for _ in 0..max_steps {
                if draft_before_cursor(&self.editor).len() <= target_len {
                    break;
                }
                self.editor
                    .perform(text_editor::Action::Edit(text_editor::Edit::Backspace));
            }
        }
        self.editor
            .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                Arc::new(format!("{replacement} ")),
            )));
        self.completions.clear();
        self.completion_index = None;
        self.history_cursor = None;
        self.refresh_draft_help();
    }

    pub(crate) fn unique_history_desc(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for entry in self.history.iter().rev() {
            let trimmed = entry.kcats_source.trim();
            if trimmed.is_empty() {
                continue;
            }
            if out.last().map(String::as_str) != Some(trimmed) {
                out.push(trimmed.to_string());
            }
        }
        out
    }

    pub(crate) fn refresh_personas(&mut self) {
        self.personas = self.node.personas();
        self.active_persona = self.node.active_persona();
        self.identity = self.node.public_identity();
        self.onboarding.qr_personas = self.personas.clone();
        self.active_weave_persona_status = self
            .active_weave_id
            .as_ref()
            .and_then(|wid| self.node.weave_persona_status(wid.clone()));
        let mut map = HashMap::new();
        for w in &self.weaves {
            if let Some(st) = self.node.weave_persona_status(w.weave_id.clone()) {
                map.insert(w.weave_id.clone(), st);
            }
        }
        self.weave_persona_statuses = map;
    }

    pub(crate) fn mark_weave_user_submit(&mut self) {
        if self
            .active_weave_id
            .as_deref()
            .is_some_and(|w| w != "workspace")
        {
            self.weave_feed_at_bottom = true;
            self.weave_feed_unread_below = 0;
            self.weave_feed_force_follow_until =
                Some(std::time::Instant::now() + std::time::Duration::from_millis(2500));
            self.pending_weave_scroll_bottom = true;
        }
    }

    pub(crate) fn refresh_active_weave_scope(&mut self, wid: &str) {
        let prev_ctx = self.weave_feed_last_ctx.clone();
        let prev_len = self.weave_items.len();
        let prev_last_id = self.weave_items.last().map(|i| i.id.clone());

        if wid == "workspace" {
            self.weave_scope = None;
            self.weave_items = self.node.weave_items(wid.to_string());
            self.weave_feed_last_ctx = Some((wid.to_string(), None));
            self.weave_feed_unread_below = 0;
        } else {
            let scope = self.node.weave_scope_view(wid.to_string());
            let focus_id = scope.focus_id.clone();
            self.weave_items = scope.items.clone();
            self.weave_scope = Some(scope);

            let next_ctx = (wid.to_string(), focus_id);
            let switched = prev_ctx.as_ref() != Some(&next_ctx);
            self.weave_feed_last_ctx = Some(next_ctx);

            let next_len = self.weave_items.len();
            let next_last_id = self.weave_items.last().map(|i| i.id.clone());
            let has_new = next_len > prev_len
                || (next_len > 0 && next_last_id != prev_last_id && next_len >= prev_len);
            let in_force = self
                .weave_feed_force_follow_until
                .is_some_and(|t| std::time::Instant::now() <= t);

            if switched {
                self.weave_feed_at_bottom = true;
                self.weave_feed_unread_below = 0;
                self.pending_weave_scroll_bottom = true;
            } else if has_new || in_force {
                if self.weave_feed_at_bottom || in_force {
                    self.weave_feed_at_bottom = true;
                    self.weave_feed_unread_below = 0;
                    self.pending_weave_scroll_bottom = true;
                } else if has_new {
                    self.weave_feed_unread_below += next_len.saturating_sub(prev_len).max(1);
                }
            }
        }
        if self.has_visible_map() {
            crate::map_widget::arm_map_convergence();
        }
    }

    pub(crate) fn refresh_weaves(&mut self) {
        self.weaves = self.node.weaves();
        self.pending_intros = self.node.pending_introductions();
        self.trusted_contacts = self.node.trusted_contacts();
        self.starter_weaves = self.node.starter_weaves();
        if let Some(wid) = self.active_weave_id.clone() {
            if !self.weaves.iter().any(|w| w.weave_id == wid) {
                self.active_weave_id = None;
                self.weave_items.clear();
                self.weave_scope = None;
                self.active_provenance = None;
                self.confirm_delete_weave = None;
                self.node.set_active_foreground_weave(None);
            } else {
                self.refresh_active_weave_scope(&wid);
                self.active_provenance = self.node.contact_provenance(wid);
            }
        } else {
            self.weave_scope = None;
            self.active_provenance = None;
        }
        self.refresh_personas();
        self.refresh_open_modals_relations();
    }

    pub(crate) fn refresh_for_weave_updates(&mut self, updated_wids: &HashSet<String>) {
        let prev_ids: Vec<String> = self.weaves.iter().map(|w| w.weave_id.clone()).collect();
        self.weaves = self.node.weaves();
        let weave_set_changed = self.weaves.len() != prev_ids.len()
            || self
                .weaves
                .iter()
                .zip(prev_ids.iter())
                .any(|(w, old)| w.weave_id != *old);
        self.pending_intros = self.node.pending_introductions();
        if weave_set_changed {
            self.trusted_contacts = self.node.trusted_contacts();
            self.starter_weaves = self.node.starter_weaves();
        }
        if let Some(wid) = self.active_weave_id.clone() {
            if !self.weaves.iter().any(|w| w.weave_id == wid) {
                self.active_weave_id = None;
                self.weave_items.clear();
                self.weave_scope = None;
                self.active_provenance = None;
                self.confirm_delete_weave = None;
                self.node.set_active_foreground_weave(None);
            } else if weave_set_changed || updated_wids.is_empty() || updated_wids.contains(&wid) {
                self.refresh_active_weave_scope(&wid);
                if weave_set_changed || self.active_provenance.is_none() {
                    self.active_provenance = self.node.contact_provenance(wid);
                }
            }
        } else {
            self.weave_scope = None;
            self.active_provenance = None;
        }
        if weave_set_changed {
            self.refresh_personas();
        }
        if (self.doc_reader.is_some() || self.relations_modal.is_some())
            && (weave_set_changed
                || updated_wids.is_empty()
                || self
                    .active_weave_id
                    .as_ref()
                    .is_some_and(|w| updated_wids.contains(w)))
        {
            self.refresh_open_modals_relations();
        }
    }

    pub(crate) fn select_weave(&mut self, wid: String) {
        self.confirm_delete_weave = None;
        self.sidebar_tab = SidebarTab::Weaves;
        self.active_weave_id = Some(wid.clone());
        if let Ok(st) = self.node.select_weave_and_act_as(wid.clone()) {
            self.active_weave_persona_status = Some(st);
        } else {
            self.node.set_active_foreground_weave(Some(wid.clone()));
        }
        self.active_provenance = self.node.contact_provenance(wid.clone());
        self.refresh_active_weave_scope(&wid);
        self.refresh_personas();
        if self
            .active_notification
            .as_ref()
            .is_some_and(|n| n.weave_id == wid)
        {
            self.active_notification = None;
        }
        self.refresh_stack_and_suggestions();
    }

    pub(crate) fn refresh_doc_composer_preview(&mut self) {
        if let Some(ref mut comp) = self.doc_composer {
            if comp.split_preview {
                comp.preview_tree = Some(self.node.preview_markdown_draft(
                    comp.title.clone(),
                    comp.summary.clone(),
                    comp.body.text(),
                ));
            } else {
                comp.preview_tree = None;
            }
        }
    }

    pub(crate) fn open_document_reader(&mut self, item_handle: Option<String>, doc_id: String) {
        let next_base = doc_id.split('#').next().unwrap_or(&doc_id);
        let history = self
            .doc_reader
            .as_ref()
            .map(|dr| {
                let mut h = dr.history.clone();
                if dr.doc_id != next_base {
                    h.push((dr.item_handle.clone(), dr.doc_id.clone()));
                }
                h
            })
            .unwrap_or_default();
        self.open_document_reader_with_history(item_handle, next_base.to_string(), history);
    }

    pub(crate) fn open_document_reader_with_history(
        &mut self,
        item_handle: Option<String>,
        doc_id: String,
        history: Vec<(Option<String>, String)>,
    ) {
        let lookup = item_handle.clone().unwrap_or_else(|| doc_id.clone());
        let _ = self.node.ensure_document_synced(lookup.clone());
        let tree_opt = self
            .node
            .inspect_item_by_handle_or_id(lookup)
            .or_else(|| self.node.inspect_item_by_handle_or_id(doc_id.clone()));
        if let Some(tree) = tree_opt {
            let eff_id = match tree.nodes.get(tree.root as usize).map(|n| &n.kind) {
                Some(UiKind::Document { doc_id: ref d, .. }) if !d.is_empty() => d.clone(),
                _ => tree
                    .nodes
                    .get(tree.root as usize)
                    .and_then(|n| n.item_id.clone())
                    .unwrap_or_else(|| doc_id.clone()),
            };
            let relations = self.node.inspect_item_relations(eff_id.clone());
            self.doc_reader = Some(DocReaderState {
                doc_id: eff_id,
                item_handle,
                tree,
                relations,
                history,
            });
        } else {
            self.last_error = Some(format!("Could not open document '{doc_id}'."));
        }
    }

    pub(crate) fn refresh_open_modals_relations(&mut self) {
        if let Some(ref mut dr) = self.doc_reader {
            let tree_opt = (!dr.doc_id.is_empty())
                .then(|| self.node.inspect_item_by_handle_or_id(dr.doc_id.clone()))
                .flatten()
                .or_else(|| {
                    dr.item_handle
                        .clone()
                        .and_then(|h| self.node.inspect_item_by_handle_or_id(h))
                });
            if let Some(tree) = tree_opt {
                dr.tree = tree;
            }
            dr.relations = self.node.inspect_item_relations(dr.doc_id.clone());
        }
        if let Some(ref mut rm) = self.relations_modal {
            let tid = rm.view.target_id.clone();
            rm.target_tree = self.node.inspect_item_by_handle_or_id(tid.clone());
            rm.view = self.node.inspect_item_relations(tid);
        }
    }

    pub(crate) fn submit_response_draft(&mut self, stack_slot: Option<u32>) {
        let Some(ref mut draft) = self.response_draft else {
            return;
        };
        let Some(opt) = draft.targets.get(draft.selected_idx).cloned() else {
            draft.error = Some("No destination selected.".to_string());
            return;
        };
        let out = self.node.send_response(
            draft.target_handle.clone(),
            opt.kind.clone(),
            opt.target_id.clone(),
            draft.text.clone(),
            stack_slot,
        );
        if out.ok {
            let label = opt.label;
            self.response_draft = None;
            self.last_error = None;
            self.status_note = Some(format!("Published response -> {label}"));
            self.refresh_stack_and_suggestions();
            self.refresh_weaves();
        } else if let Some(ref mut d) = self.response_draft {
            d.error = out.error_message;
        }
    }

    pub(crate) fn apply_eval_outcome(&mut self, outcome: EvalOutcome) {
        self.eval_in_flight = false;
        if self
            .status_note
            .as_deref()
            .is_some_and(|s| s.starts_with("⏳ Evaluating"))
        {
            self.status_note = None;
        }
        if outcome.ok {
            self.last_error = None;
            self.selected_slot = 0;
        } else {
            self.last_error = outcome.error_message;
        }
        self.refresh_stack_and_suggestions();
        self.refresh_weaves();
    }

    pub(crate) fn begin_eval_code_async(
        &mut self,
        code: String,
    ) -> Option<impl std::future::Future<Output = Message> + Send + 'static> {
        if self.eval_in_flight {
            return None;
        }
        let trimmed = code.trim().to_string();
        if trimmed.is_empty() {
            return None;
        }
        self.mark_weave_user_submit();
        self.eval_in_flight = true;
        let preview: String = trimmed.chars().take(36).collect();
        self.status_note = Some(format!("⏳ Evaluating `{preview}`…"));
        let node = Arc::clone(&self.node);
        let ctx = self.active_context_id();
        Some(async move {
            let outcome = tokio::task::spawn_blocking(move || node.eval_kcats(ctx, trimmed))
                .await
                .unwrap_or_else(|e| EvalOutcome {
                    ok: false,
                    error_message: Some(format!("Evaluation task failed: {e}")),
                    stack_depth: 0,
                });
            Message::EvalFinished { outcome }
        })
    }

    pub(crate) fn eval_code_async(&mut self, code: String) -> Task<Message> {
        match self.begin_eval_code_async(code) {
            Some(fut) => Task::perform(fut, std::convert::identity),
            None => Task::none(),
        }
    }

    pub(crate) fn eval_code(&mut self, code: String) -> Task<Message> {
        #[cfg(test)]
        {
            let trimmed = code.trim().to_string();
            if trimmed.is_empty() {
                return Task::none();
            }
            self.mark_weave_user_submit();
            let outcome = self.node.eval_kcats(self.active_context_id(), trimmed);
            self.apply_eval_outcome(outcome);
            return Task::none();
        }
        #[cfg(not(test))]
        {
            self.eval_code_async(code)
        }
    }

    pub(crate) fn title(&self) -> String {
        match &self.active_weave_id {
            Some(wid) => {
                let name = self
                    .weaves
                    .iter()
                    .find(|w| &w.weave_id == wid)
                    .map(|w| w.title.as_str())
                    .unwrap_or(wid.as_str());
                format!("Subverse Workbench — {name}")
            }
            None => "Subverse Workbench — Local IDE".to_string(),
        }
    }

    pub(crate) fn theme(&self) -> Theme {
        if self.dark_mode {
            Theme::Dark
        } else {
            Theme::Light
        }
    }

    pub(crate) fn map_window_event(
        event: iced::Event,
        _status: iced::event::Status,
        _window: iced::window::Id,
    ) -> Option<Message> {
        match event {
            iced::Event::Window(iced::window::Event::Focused) => Some(Message::WindowFocused),
            iced::Event::Window(iced::window::Event::FileDropped(path)) => {
                Some(Message::ImageFileDropped(path))
            }
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) => Some(Message::CloseLightbox),
            _ => None,
        }
    }

    pub(crate) fn map_drag_event(
        event: iced::Event,
        _status: iced::event::Status,
        _window: iced::window::Id,
    ) -> Option<Message> {
        match event {
            iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                Some(Message::StackDragMoved(position))
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                Some(Message::StackDragReleased)
            }
            _ => None,
        }
    }

    pub(crate) fn map_entropy_key_event(
        event: iced::Event,
        _status: iced::event::Status,
        _window: iced::window::Id,
    ) -> Option<Message> {
        match event {
            iced::Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) => {
                Some(Message::EntropyKeyPress(format!("{key:?}")))
            }
            _ => None,
        }
    }

    pub(crate) fn subscription(&self) -> Subscription<Message> {
        let rx = self.event_rx.clone();
        let node_sub = Subscription::run_with_id(
            "subverse-node-events",
            stream::unfold(rx, |rx| async move {
                rx.recv_async()
                    .await
                    .ok()
                    .map(|ev| (Message::NodeEvent(ev), rx))
            }),
        );
        let win_sub = iced::event::listen_with(Self::map_window_event);
        let loc_rx = self.location_prompt_rx.clone();
        let loc_prompt_sub = Subscription::run_with_id(
            "subverse-location-permission-prompts",
            stream::unfold(loc_rx, |rx| async move {
                rx.recv_async()
                    .await
                    .ok()
                    .map(|tx| (Message::LocationPermissionRequested(tx), rx))
            }),
        );
        let mut subs = vec![node_sub, win_sub, loc_prompt_sub];
        if self.onboarding.status.stage == OnboardingStage::Unprovisioned
            && self.onboarding.welcome_choice == WelcomeChoice::CollectingEntropy
        {
            subs.push(iced::event::listen_with(Self::map_entropy_key_event));
        }
        if self.stack_drag.is_some() {
            subs.push(iced::event::listen_with(Self::map_drag_event));
        }
        if self.voice_recorder.is_some() || self.audio_player.is_active() {
            subs.push(
                iced::time::every(std::time::Duration::from_millis(80))
                    .map(|_| Message::AudioTick),
            );
        }
        if self.open_drawer == Some(TopDrawer::Mesh) {
            subs.push(
                iced::time::every(std::time::Duration::from_secs(2))
                    .map(|_| Message::PollMeshDrawer),
            );
        }
        let ticks_left = crate::map_widget::DESKTOP_MAP_CONVERGENCE_TICKS_LEFT
            .load(std::sync::atomic::Ordering::Relaxed);
        let map_converging = ticks_left > 0 && self.has_visible_map();
        if map_converging {
            let interval_ms = if ticks_left > crate::map_widget::MAX_MAP_CONVERGENCE_TICKS - 6 {
                450
            } else {
                1200
            };
            subs.push(
                iced::time::every(std::time::Duration::from_millis(interval_ms))
                    .map(|_| Message::MapConvergenceTick),
            );
        }
        Subscription::batch(subs)
    }

    pub(crate) fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::NodeEvent(first_ev) => {
                let mut need_stack = false;
                let mut need_full_weaves = false;
                let mut updated_wids: HashSet<String> = HashSet::new();
                let mut latest_net: Option<HostNetworkState> = None;
                let mut need_mesh = false;
                let mut need_onboarding = false;
                let mut need_qr = false;
                let mut need_device_pair = false;
                let mut notifications: Vec<NotificationPayload> = Vec::new();

                let mut push_ev = |ev: NodeEvent| match ev {
                    NodeEvent::StackChanged { .. } => {
                        need_stack = true;
                    }
                    NodeEvent::WeaveUpdated { weave_id } => {
                        if !weave_id.is_empty() {
                            updated_wids.insert(weave_id);
                        } else {
                            need_full_weaves = true;
                        }
                    }
                    NodeEvent::NetworkChanged { state } => {
                        latest_net = Some(state);
                        need_mesh = true;
                    }
                    NodeEvent::PeersChanged { .. } => {
                        need_mesh = true;
                        need_full_weaves = true;
                    }
                    NodeEvent::OnboardingChanged => {
                        need_onboarding = true;
                        need_stack = true;
                        need_full_weaves = true;
                    }
                    NodeEvent::QrIntroChanged => {
                        need_qr = true;
                        need_full_weaves = true;
                    }
                    NodeEvent::DevicePairChanged => {
                        need_device_pair = true;
                        need_full_weaves = true;
                    }
                    NodeEvent::Notify { notification } => {
                        notifications.push(notification);
                    }
                };

                push_ev(first_ev);
                while let Ok(next_ev) = self.event_rx.try_recv() {
                    push_ev(next_ev);
                }

                if let Some(state) = latest_net {
                    self.net_state = state;
                }
                if need_device_pair {
                    let st = self.node.device_pair_status();
                    self.onboarding.sync_pair_stage(st);
                }
                if need_onboarding || need_device_pair {
                    self.delegation_info = self.node.device_delegation_info();
                    self.onboarding.status = self.node.onboarding_status();
                    self.identity = self.node.public_identity();
                    self.schemas = self.node.loaded_schemas();
                }
                if need_qr {
                    self.onboarding.sync_qr_stage(self.node.qr_intro_status());
                }
                if need_mesh {
                    self.mesh = self.node.peer_mesh_status();
                }
                if need_stack {
                    self.refresh_stack_and_suggestions();
                }
                if need_full_weaves {
                    self.refresh_weaves();
                } else if !updated_wids.is_empty() {
                    self.refresh_for_weave_updates(&updated_wids);
                }
                for notification in notifications {
                    self.status_note =
                        Some(format!("🔔 {}: {}", notification.title, notification.body));
                    self.active_notification = Some(notification.clone());
                    #[cfg(all(target_os = "linux", not(test)))]
                    {
                        let _ = std::process::Command::new("notify-send")
                            .arg(&notification.title)
                            .arg(&notification.body)
                            .spawn();
                    }
                }
            }

            Message::ToggleTheme => {
                self.dark_mode = !self.dark_mode;
            }

            Message::ToggleDrawer(drawer) => {
                if self.open_drawer == Some(drawer) {
                    self.open_drawer = None;
                } else {
                    if drawer == TopDrawer::Mesh {
                        self.mesh = self.node.peer_mesh_status();
                        self.saved_relays = self.node.saved_relays();
                    }
                    self.open_drawer = Some(drawer);
                }
            }

            Message::SelectSidebarTab(tab) => {
                self.sidebar_tab = tab;
            }

            Message::SchemaFilterChanged(q) => {
                self.schema_filter = q;
            }

            Message::FocusWorkbench => {
                self.active_weave_id = None;
                self.active_provenance = None;
                self.active_weave_persona_status = None;
                self.confirm_delete_weave = None;
                self.node.set_active_foreground_weave(None);
                self.weave_items.clear();
                self.weave_scope = None;
                self.refresh_personas();
                self.refresh_draft_help();
            }

            Message::SelectWeave(wid) => {
                self.select_weave(wid);
            }

            Message::SetWeaveFocus(wid, focus_id) => {
                self.node.set_weave_focus(wid, focus_id);
                self.refresh_weaves();
            }

            Message::PopWeaveFocus(wid) => {
                self.node.pop_weave_focus(wid);
                self.refresh_weaves();
            }

            Message::SetWeaveScopeMode(wid, mode) => {
                self.node.set_weave_scope_mode(wid, mode);
                self.refresh_weaves();
            }

            Message::SwitchActivePersona(root) => {
                match self.node.set_active_persona(root) {
                    Ok(info) => {
                        self.last_error = None;
                        self.status_note = Some(format!("Acting as {}", info.display_name));
                    }
                    Err(msg) => {
                        self.last_error = Some(msg);
                    }
                }
                self.refresh_personas();
                self.refresh_stack_and_suggestions();
            }

            Message::ToggleNewPersonaForm => {
                if self.onboarding.profile_modal_open
                    && self.onboarding.profile_modal_mode == ProfileModalMode::CreateNew
                {
                    self.onboarding.profile_modal_open = false;
                    self.onboarding.error = None;
                } else {
                    self.onboarding
                        .open_create_persona_modal(&self.new_persona_name, &self.new_persona_glyph);
                }
                self.new_persona_form_open = false;
            }

            Message::OpenEditProfileModal => {
                if self.active_persona.is_anonymous {
                    self.last_error =
                        Some("Anonymous personas do not publish a public profile.".to_string());
                } else {
                    let draft = self.node.active_persona_profile_draft();
                    let preview = self
                        .identity
                        .avatar_bytes
                        .as_ref()
                        .and_then(|b| crate::ui_tree::cached_image_for_bytes(b))
                        .map(|(h, _)| h);
                    self.onboarding.open_edit_persona_modal(
                        draft,
                        &self.active_persona.avatar_glyph,
                        preview,
                    );
                    self.new_persona_form_open = false;
                }
            }

            Message::NewPersonaNameChanged(v) => {
                if self.onboarding.profile_modal_open
                    && self.onboarding.profile_modal_mode == ProfileModalMode::CreateNew
                {
                    self.onboarding.profile_display_name = v.clone();
                }
                self.new_persona_name = v;
            }

            Message::NewPersonaGlyphChanged(v) => {
                if self.onboarding.profile_modal_open
                    && self.onboarding.profile_modal_mode == ProfileModalMode::CreateNew
                {
                    self.onboarding.profile_avatar_glyph = v.clone();
                }
                self.new_persona_glyph = v;
            }

            Message::CreateNamedPersonaSubmit => {
                if self.onboarding.profile_modal_open
                    && self.onboarding.profile_modal_mode == ProfileModalMode::CreateNew
                {
                    return self.update(Message::Onboarding(OnboardingAction::CompleteProfile));
                }
                let name = self.new_persona_name.trim().to_string();
                let glyph = (!self.new_persona_glyph.trim().is_empty())
                    .then(|| self.new_persona_glyph.trim().to_string());
                match self.node.create_named_persona(name, glyph) {
                    Ok(info) => {
                        self.new_persona_form_open = false;
                        self.new_persona_name.clear();
                        self.new_persona_glyph = "🙂".to_string();
                        self.last_error = None;
                        self.status_note = Some(format!(
                            "Created & switched to {}",
                            info.display_name
                        ));
                    }
                    Err(msg) => {
                        self.last_error = Some(msg);
                    }
                }
                self.refresh_weaves();
                self.refresh_stack_and_suggestions();
            }

            Message::CreateAnonymousPersona => {
                match self.node.create_anonymous_persona(None) {
                    Ok(info) => {
                        self.last_error = None;
                        self.status_note = Some(format!(
                            "Acting as lazy anonymous persona {}",
                            info.display_name
                        ));
                    }
                    Err(msg) => {
                        self.last_error = Some(msg);
                    }
                }
                self.refresh_weaves();
                self.refresh_stack_and_suggestions();
            }

            Message::UnmaskWeaveAs(target_root) => {
                if let Some(ref wid) = self.active_weave_id {
                    let out = self.node.link_local_persona_in_weave(wid.clone(), target_root);
                    if out.ok {
                        self.last_error = None;
                        self.status_note = Some("Sent counterparty-scoped identity link".to_string());
                    } else {
                        self.last_error = out.error_message;
                    }
                    self.refresh_weaves();
                }
            }

            Message::InputDraftChanged(text) => {
                self.input_draft = text;
            }

            Message::SendToWeave => {
                if let Some(wid) = self.active_weave_id.clone() {
                    let writable = self
                        .active_weave_persona_status
                        .as_ref()
                        .map(|s| s.writable_by_active)
                        .unwrap_or(true);
                    if !writable {
                        let owner_lbl = self
                            .active_weave_persona_status
                            .as_ref()
                            .and_then(|s| s.owner.as_ref())
                            .map(|o| o.display_name.clone())
                            .unwrap_or_else(|| "another persona".to_string());
                        self.last_error = Some(format!(
                            "Read-only while acting as {} — owned by {}",
                            self.active_persona.display_name, owner_lbl
                        ));
                    } else {
                        let msg = self.input_draft.trim().to_string();
                        if !msg.is_empty() {
                            self.mark_weave_user_submit();
                            self.node.send_to_weave(wid.clone(), msg);
                            self.input_draft.clear();
                            self.refresh_weaves();
                        }
                    }
                }
            }

            Message::PushWeavePipe => {
                if let Some(ref wid) = self.active_weave_id {
                    self.node.push_weave_pipe(wid.clone());
                    self.selected_slot = 0;
                    self.refresh_stack_and_suggestions();
                }
            }

            Message::InspectWeaveProgram => {
                if let Some(ref wid) = self.active_weave_id {
                    if let Some(src) = self.node.inspect_weave_program(wid.clone()) {
                        self.editor = text_editor::Content::with_text(&src);
                    }
                }
            }

            Message::EditWeaveNotifyPolicy => {
                if let Some(w) = self.active_weave_summary() {
                    let cmd = format!(
                        "node [notify policy] 🔍 [\"{}\" [{}]] ask 📤 •🗑️",
                        w.weave_id, w.notify_predicate
                    );
                    self.editor = text_editor::Content::with_text(&cmd);
                }
            }

            Message::ToggleStarterWeaves => {
                self.show_starter_weaves = !self.show_starter_weaves;
                self.starter_weaves = self.node.starter_weaves();
            }

            Message::EnableBatteryWeave(bid) => {
                let out = self.node.enable_battery_weave(bid.clone());
                if !out.ok {
                    self.last_error = out.error_message;
                } else {
                    self.last_error = None;
                }
                self.refresh_weaves();
                if out.ok {
                    let target_wid = self
                        .starter_weaves
                        .iter()
                        .find(|s| s.battery_id == bid)
                        .map(|s| s.weave_id.clone());
                    if let Some(wid) = target_wid
                        .filter(|wid| self.weaves.iter().any(|w| &w.weave_id == wid))
                    {
                        self.select_weave(wid);
                    }
                }
            }

            Message::ToggleHiddenWeaves => {
                self.show_hidden_weaves = !self.show_hidden_weaves;
            }

            Message::SetWeaveHidden(wid, hidden) => {
                let out = self.node.set_weave_hidden(wid, hidden);
                if !out.ok {
                    self.last_error = out.error_message;
                } else {
                    self.last_error = None;
                }
                self.refresh_weaves();
            }

            Message::RequestDeleteWeave(wid) => {
                self.confirm_delete_weave = Some(wid);
            }

            Message::CancelDeleteWeave => {
                self.confirm_delete_weave = None;
            }

            Message::ConfirmDeleteWeave(wid) => {
                self.confirm_delete_weave = None;
                let out = self.node.delete_weave(wid);
                if !out.ok {
                    self.last_error = out.error_message;
                } else {
                    self.last_error = None;
                }
                self.refresh_weaves();
                self.refresh_draft_help();
            }

            Message::ResumeWeave(wid) => {
                let out = self.node.resume_weave(wid);
                if !out.ok {
                    self.last_error = out.error_message;
                } else {
                    self.last_error = None;
                }
                self.refresh_weaves();
            }

            Message::StackPillPressed(idx) => {
                self.stack_drag = Some(StackDragState {
                    slot: idx,
                    origin: None,
                    current: None,
                    active: false,
                });
                self.weave_drop_target = None;
                self.stack_slot_drop_target = None;
            }

            Message::StackDragMoved(pos) => {
                if let Some(ref mut drag) = self.stack_drag {
                    let origin = *drag.origin.get_or_insert(pos);
                    drag.current = Some(pos);
                    if !drag.active && origin.distance(pos) >= 6.0 {
                        drag.active = true;
                    }
                }
            }

            Message::StackDragReleased => {
                let drag = self.stack_drag.take();
                let stack_target = self.stack_slot_drop_target.take();
                let drop_target = self.weave_drop_target.take();
                if let Some(drag) = drag {
                    if !drag.active {
                        self.selected_slot = drag.slot;
                        self.inspected_tree = self.node.inspect_slot(drag.slot);
                    } else if let Some(dst_idx) = stack_target.filter(|&d| d != drag.slot) {
                        let src_pill_opt = self.stack.get(drag.slot as usize).cloned();
                        let dst_pill_opt = self.stack.get(dst_idx as usize).cloned();
                        if let (Some(src_pill), Some(dst_pill)) = (src_pill_opt, dst_pill_opt) {
                            match can_drag_put_into(&src_pill, &dst_pill) {
                                Ok(()) => {
                                    let out = self.node.put_into(drag.slot, dst_idx);
                                    if !out.ok {
                                        self.last_error = out.error_message;
                                    } else {
                                        self.last_error = None;
                                        self.selected_slot = 0;
                                        let src_label = if is_empty_list_pill(&src_pill) {
                                            "🔳"
                                        } else {
                                            src_pill.type_name.as_str()
                                        };
                                        self.status_note = Some(format!(
                                            "Put {src_label} into {}",
                                            format_pill_paren_label(&dst_pill)
                                        ));
                                    }
                                    self.refresh_stack_and_suggestions();
                                    self.refresh_weaves();
                                }
                                Err(msg) => {
                                    if dst_pill.is_append_only {
                                        self.last_error = Some(msg.to_string());
                                    }
                                }
                            }
                        }
                    } else if let Some(wid) = drop_target {
                        let accepts_input = self
                            .weaves
                            .iter()
                            .any(|w| w.weave_id == wid && w.has_local_input)
                            && self
                                .weave_persona_statuses
                                .get(&wid)
                                .map(|s| s.writable_by_active)
                                .unwrap_or(true);
                        let can_send = self
                            .stack
                            .get(drag.slot as usize)
                            .is_some_and(|p| p.can_send_to_weave);
                        if accepts_input && can_send {
                            if self.active_weave_id.as_deref() == Some(wid.as_str()) {
                                self.mark_weave_user_submit();
                            }
                            let out = self.node.send_stack_slot_to_weave(drag.slot, wid.clone());
                            if !out.ok {
                                self.last_error = out.error_message;
                            } else {
                                self.last_error = None;
                                self.status_note = Some(format!("Sent stack #{} to {wid}", drag.slot));
                            }
                            self.refresh_stack_and_suggestions();
                            self.refresh_weaves();
                        } else if !can_send {
                            self.last_error = Some(
                                "This stack value cannot be sent directly to a weave.".to_string(),
                            );
                        }
                    }
                }
            }

            Message::WeaveDropTargetEnter(wid) => {
                if self.stack_drag.is_some() {
                    self.weave_drop_target = Some(wid);
                    self.stack_slot_drop_target = None;
                }
            }

            Message::WeaveDropTargetExit(wid) => {
                if self.weave_drop_target.as_deref() == Some(wid.as_str()) {
                    self.weave_drop_target = None;
                }
            }

            Message::StackSlotDropTargetEnter(slot) => {
                if self.stack_drag.as_ref().is_some_and(|d| d.slot != slot) {
                    self.stack_slot_drop_target = Some(slot);
                    self.weave_drop_target = None;
                }
            }

            Message::StackSlotDropTargetExit(slot) => {
                if self.stack_slot_drop_target == Some(slot) {
                    self.stack_slot_drop_target = None;
                }
            }

            Message::ToggleWorkbenchInspector => {
                self.show_workbench_inspector = !self.show_workbench_inspector;
            }

            Message::ToggleStackEdit => {
                self.stack_edit_mode = !self.stack_edit_mode;
            }

            Message::DropStackSlot(idx) => {
                self.node.drop_slot(idx);
                self.refresh_stack_and_suggestions();
            }

            Message::MoveStackSlot { from, to } => {
                self.node.reorder_stack(from, to);
                self.selected_slot = to.min(self.stack.len().saturating_sub(1) as u32);
                self.refresh_stack_and_suggestions();
            }

            Message::SwapTopTwo => {
                if self.stack.len() >= 2 {
                    self.node.reorder_stack(0, 1);
                    self.selected_slot = 0;
                    self.refresh_stack_and_suggestions();
                }
            }

            Message::PutTosInto(container_idx) => {
                let out = self.node.put_into(0, container_idx);
                if !out.ok {
                    self.last_error = out.error_message;
                } else {
                    self.last_error = None;
                    self.selected_slot = 0;
                }
                self.refresh_stack_and_suggestions();
                self.refresh_weaves();
            }

            Message::SendSlotToWeave(slot_idx) => {
                if let Some(ref wid) = self.active_weave_id.clone() {
                    self.mark_weave_user_submit();
                    let out = self.node.send_stack_slot_to_weave(slot_idx, wid.clone());
                    if !out.ok {
                        self.last_error = out.error_message;
                    } else {
                        self.last_error = None;
                    }
                    self.refresh_stack_and_suggestions();
                    self.refresh_weaves();
                }
            }

            Message::RunWord(code) => {
                return self.eval_code(code);
            }

            Message::InsertWord(word) => {
                let draft = draft_before_cursor(&self.editor);
                let needs_leading_space = !draft.is_empty()
                    && !draft.ends_with(|c: char| c.is_whitespace() || c == '[');
                let insertion = if needs_leading_space {
                    format!(" {word} ")
                } else {
                    format!("{word} ")
                };
                self.editor
                    .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                        Arc::new(insertion),
                    )));
                self.history_cursor = None;
                self.refresh_draft_help();
                return self.focus_editor_task();
            }

            Message::ChipWordClicked(word) => {
                if self.editor.text().trim().is_empty() {
                    return self.eval_code(word);
                } else {
                    return self.update(Message::InsertWord(word));
                }
            }

            Message::ToggleWordsExpanded => {
                self.words_expanded = !self.words_expanded;
            }

            Message::SelectWordModule(module) => {
                self.selected_word_module = module;
            }

            Message::InspectWord(word) => {
                if self.inspected_word.as_deref() == Some(word.as_str()) {
                    self.inspected_word = None;
                } else {
                    self.inspected_word = Some(word);
                }
            }

            Message::CloseInspectedWord => {
                self.inspected_word = None;
            }

            Message::EditorAction(action) => {
                let is_edit = matches!(action, text_editor::Action::Edit(_));
                self.editor.perform(action);
                if is_edit {
                    self.history_cursor = None;
                }
                self.refresh_draft_help();
            }

            Message::EditorOpenBracket => {
                let draft = draft_before_cursor(&self.editor);
                let scan = subverse_core::word_help::tokenize_kcats_draft(&draft);
                if !scan.in_string && !scan.in_comment {
                    if let Some(selected) = self.editor.selection() {
                        self.editor
                            .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                                Arc::new(format!("[{selected}]")),
                            )));
                    } else {
                        self.editor
                            .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                                Arc::new("[]".to_string()),
                            )));
                        self.editor
                            .perform(text_editor::Action::Move(text_editor::Motion::Left));
                    }
                } else {
                    self.editor
                        .perform(text_editor::Action::Edit(text_editor::Edit::Insert('[')));
                }
                self.history_cursor = None;
                self.refresh_draft_help();
            }

            Message::EditorCloseBracket => {
                let draft = draft_before_cursor(&self.editor);
                let scan = subverse_core::word_help::tokenize_kcats_draft(&draft);
                if self.editor.selection().is_none()
                    && !scan.in_string
                    && !scan.in_comment
                    && char_after_cursor(&self.editor) == Some(']')
                {
                    self.editor
                        .perform(text_editor::Action::Move(text_editor::Motion::Right));
                } else {
                    self.editor
                        .perform(text_editor::Action::Edit(text_editor::Edit::Insert(']')));
                }
                self.history_cursor = None;
                self.refresh_draft_help();
            }

            Message::EditorBackspace => {
                let draft = draft_before_cursor(&self.editor);
                let scan = subverse_core::word_help::tokenize_kcats_draft(&draft);
                if self.editor.selection().is_none() && !scan.in_string && !scan.in_comment {
                    if draft.ends_with('[') && char_after_cursor(&self.editor) == Some(']') {
                        self.editor
                            .perform(text_editor::Action::Edit(text_editor::Edit::Backspace));
                        self.editor
                            .perform(text_editor::Action::Edit(text_editor::Edit::Delete));
                    } else if draft.ends_with("[]") {
                        self.editor
                            .perform(text_editor::Action::Edit(text_editor::Edit::Backspace));
                        self.editor
                            .perform(text_editor::Action::Edit(text_editor::Edit::Backspace));
                    } else {
                        self.editor
                            .perform(text_editor::Action::Edit(text_editor::Edit::Backspace));
                    }
                } else {
                    self.editor
                        .perform(text_editor::Action::Edit(text_editor::Edit::Backspace));
                }
                self.history_cursor = None;
                self.refresh_draft_help();
            }

            Message::AcceptSelectedCompletion => {
                let idx = self.completion_index.unwrap_or(0);
                if let Some(comp) = self.completions.get(idx).cloned() {
                    self.accept_completion_str(comp.word);
                    return self.focus_editor_task();
                }
            }

            Message::AcceptCompletion(word) => {
                self.accept_completion_str(word);
                return self.focus_editor_task();
            }

            Message::CompletionTab { reverse } => {
                let visible_len = self.completions.len().min(MAX_VISIBLE_COMPLETIONS);
                if visible_len == 1 {
                    if let Some(comp) = self.completions.first().cloned() {
                        self.accept_completion_str(comp.word);
                        return self.focus_editor_task();
                    }
                } else if visible_len > 1 {
                    self.completion_index = Some(if reverse {
                        match self.completion_index {
                            None | Some(0) => visible_len - 1,
                            Some(idx) => idx - 1,
                        }
                    } else {
                        match self.completion_index {
                            None => 0,
                            Some(idx) => (idx + 1) % visible_len,
                        }
                    });
                }
            }

            Message::CompletionNext => {
                let visible_len = self.completions.len().min(MAX_VISIBLE_COMPLETIONS);
                if visible_len > 0 {
                    self.completion_index = Some(match self.completion_index {
                        None => 0,
                        Some(idx) => (idx + 1) % visible_len,
                    });
                }
            }

            Message::CompletionPrev => {
                let visible_len = self.completions.len().min(MAX_VISIBLE_COMPLETIONS);
                if visible_len > 0 {
                    self.completion_index = Some(match self.completion_index {
                        None | Some(0) => visible_len - 1,
                        Some(idx) => idx - 1,
                    });
                }
            }

            Message::DismissCompletions => {
                self.completions.clear();
                self.completion_index = None;
            }

            Message::HistoryPrev => {
                let entries = self.unique_history_desc();
                if !entries.is_empty() {
                    let next_idx = match self.history_cursor {
                        None => {
                            self.history_stashed_draft = self.editor.text();
                            0
                        }
                        Some(idx) => (idx + 1).min(entries.len() - 1),
                    };
                    self.history_cursor = Some(next_idx);
                    self.editor = text_editor::Content::with_text(&entries[next_idx]);
                    self.editor.perform(text_editor::Action::Move(
                        text_editor::Motion::DocumentEnd,
                    ));
                    self.refresh_draft_help();
                }
            }

            Message::HistoryNext => {
                if let Some(idx) = self.history_cursor {
                    if idx == 0 {
                        self.history_cursor = None;
                        self.editor = text_editor::Content::with_text(&self.history_stashed_draft);
                    } else {
                        let entries = self.unique_history_desc();
                        let next_idx = (idx - 1).min(entries.len().saturating_sub(1));
                        if let Some(src) = entries.get(next_idx) {
                            self.history_cursor = Some(next_idx);
                            self.editor = text_editor::Content::with_text(src);
                        } else {
                            self.history_cursor = None;
                            self.editor =
                                text_editor::Content::with_text(&self.history_stashed_draft);
                        }
                    }
                    self.editor.perform(text_editor::Action::Move(
                        text_editor::Motion::DocumentEnd,
                    ));
                    self.refresh_draft_help();
                }
            }

            Message::LoadEditorText(src) => {
                self.editor = text_editor::Content::with_text(&src);
                self.history_cursor = None;
                self.completions.clear();
                self.completion_index = None;
                self.refresh_draft_help();
            }

            Message::RunEditor => {
                if self.eval_in_flight {
                    return Task::none();
                }
                let code = self.editor.text();
                if !code.trim().is_empty() {
                    self.editor = text_editor::Content::new();
                    self.history_cursor = None;
                    self.inspected_word = None;
                    self.completions.clear();
                    self.completion_index = None;
                    self.refresh_draft_help();
                    return self.eval_code(code);
                }
            }

            Message::EvalFinished { outcome } => {
                self.apply_eval_outcome(outcome);
            }

            Message::ClearEditor => {
                self.editor = text_editor::Content::new();
                self.last_error = None;
                self.history_cursor = None;
                self.inspected_word = None;
                self.completions.clear();
                self.completion_index = None;
                self.refresh_draft_help();
            }

            Message::DismissError => {
                self.last_error = None;
                if self
                    .stack
                    .first()
                    .is_some_and(|p| p.type_name.eq_ignore_ascii_case("error"))
                {
                    self.node.drop_slot(0);
                    self.refresh_stack_and_suggestions();
                }
            }

            Message::RelayInputChanged(val) => {
                self.relay_input = val;
            }

            Message::ConnectRelay => {
                let addr = self.relay_input.trim().to_string();
                if !addr.is_empty() {
                    let out = self.node.connect_relay(addr.clone());
                    if out.ok {
                        self.status_note = Some(format!("Added relay: {addr}"));
                        self.last_error = None;
                    } else {
                        self.last_error = out.error_message;
                    }
                    self.saved_relays = self.node.saved_relays();
                    self.mesh = self.node.peer_mesh_status();
                    self.history = self.node.command_history();
                }
            }

            Message::ToggleBootstrapRelays => {
                self.show_bootstrap_relays = !self.show_bootstrap_relays;
            }

            Message::RemoveSavedRelay(addr) => {
                let out = self.node.remove_saved_relay(addr.clone());
                if out.ok {
                    self.status_note = Some(format!("Removed relay: {addr}"));
                    self.last_error = None;
                } else {
                    self.last_error = out.error_message;
                }
                self.saved_relays = self.node.saved_relays();
                self.mesh = self.node.peer_mesh_status();
            }

            Message::PollMeshDrawer => {
                self.mesh = self.node.peer_mesh_status();
                self.saved_relays = self.node.saved_relays();
            }

            Message::WindowFocused => {
                self.node.set_app_foreground(true);
                self.mesh = self.node.peer_mesh_status();
            }

            Message::MapConvergenceTick => {
                if !crate::map_widget::DESKTOP_MAP_SAW_BLURRY_IN_VIEW
                    .load(std::sync::atomic::Ordering::Relaxed)
                {
                    crate::map_widget::DESKTOP_MAP_CONVERGENCE_TICKS_LEFT
                        .store(0, std::sync::atomic::Ordering::Relaxed);
                } else {
                    let prev = crate::map_widget::DESKTOP_MAP_CONVERGENCE_TICKS_LEFT
                        .load(std::sync::atomic::Ordering::Relaxed);
                    crate::map_widget::DESKTOP_MAP_CONVERGENCE_TICKS_LEFT
                        .store(prev.saturating_sub(1), std::sync::atomic::Ordering::Relaxed);
                }
            }

            Message::RefreshMesh => {
                self.mesh = self.node.peer_mesh_status();
                self.saved_relays = self.node.saved_relays();
                self.refresh_weaves();
            }

            Message::UiTreeAction(act) => match act {
                UiAction::TapHandle(handle) => {
                    self.node.tap_item_handle(handle);
                    self.selected_slot = 0;
                    self.refresh_stack_and_suggestions();
                }
                UiAction::RunWeaveHandle(handle) => {
                    match self.node.run_weave_from_handle(&handle) {
                        Ok(wid) => {
                            self.last_error = None;
                            self.refresh_weaves();
                            self.select_weave(wid);
                        }
                        Err(err) => {
                            self.last_error = Some(err);
                        }
                    }
                }
                UiAction::OpenRunningWeave(wid) => {
                    self.refresh_weaves();
                    self.select_weave(wid);
                }
                UiAction::OpenExternalHandle(handle) => {
                    match self.node.open_handle_external(&handle) {
                        Ok(_) => {
                            self.last_error = None;
                        }
                        Err(err) => {
                            self.last_error = Some(err);
                        }
                    }
                }
                UiAction::PresentNativePimHandle(handle) => {
                    let out = self.node.present_handle_in_native_app(handle);
                    if out.ok {
                        self.last_error = None;
                    } else {
                        self.last_error = out.error_message;
                    }
                }
                UiAction::OpenFileFromStack(handle) => {
                    let node = self.node.clone();
                    self.status_note = Some("Preparing file to open…".to_string());
                    return Task::perform(
                        async move {
                            tokio::task::spawn_blocking(move || {
                                let res = node.export_file_attachment(handle, true);
                                if !res.ok {
                                    let fname = res.filename;
                                    let err = res
                                        .open_block_reason
                                        .or(res.error_message)
                                        .unwrap_or_else(|| "Failed exporting file".to_string());
                                    return (fname, Err(err));
                                }
                                let Some(path_str) = res.path else {
                                    return (
                                        res.filename,
                                        Err("Export succeeded without a path".to_string()),
                                    );
                                };
                                if let Err(e) = spawn_desktop_viewer(&path_str) {
                                    return (res.filename, Err(e));
                                }
                                (res.filename, Ok(path_str))
                            })
                            .await
                            .unwrap_or_else(|e| {
                                ("attachment".to_string(), Err(format!("Open task failed: {e}")))
                            })
                        },
                        |(filename, result)| Message::FileOpenFinished { filename, result },
                    );
                }
                UiAction::SaveFileFromStack(handle) => {
                    let node = self.node.clone();
                    self.status_note = Some("Preparing file for Save Copy…".to_string());
                    return Task::perform(
                        async move {
                            tokio::task::spawn_blocking(move || {
                                let res = node.export_file_attachment(handle, false);
                                if !res.ok {
                                    return (
                                        res.filename,
                                        Err(res
                                            .error_message
                                            .unwrap_or_else(|| "Failed exporting file".to_string())),
                                    );
                                }
                                let Some(src_path) = res.path else {
                                    return (
                                        res.filename,
                                        Err("Export succeeded without a path".to_string()),
                                    );
                                };
                                let dest_res = choose_and_copy_save_destination(
                                    Path::new(&src_path),
                                    &res.filename,
                                );
                                (res.filename, dest_res)
                            })
                            .await
                            .unwrap_or_else(|e| {
                                ("attachment".to_string(), Err(format!("Save task failed: {e}")))
                            })
                        },
                        |(filename, result)| Message::FileSaveFinished { filename, result },
                    );
                }
                UiAction::DrillDown {
                    kcats_expr,
                    item_handle,
                } => {
                    if self.selected_slot == 0 {
                        if let Some(expr) = kcats_expr {
                            return self.eval_code(expr);
                        }
                    }
                    if let Some(handle) = item_handle {
                        self.node.tap_item_handle(handle);
                        self.selected_slot = 0;
                        self.refresh_stack_and_suggestions();
                    }
                }
                UiAction::LoadSnippet(code) => {
                    self.editor = text_editor::Content::with_text(&code);
                    self.history_cursor = None;
                    self.completions.clear();
                    self.completion_index = None;
                    self.refresh_draft_help();
                }
                UiAction::PayInvoice(inv_id) => {
                    if let Some(ref wid) = self.active_weave_id.clone() {
                        self.node.pay_invoice(wid.clone(), inv_id);
                        self.refresh_weaves();
                    }
                }
                UiAction::SetCollectionMode { node_id, mode } => {
                    self.collection_modes.insert(node_id, mode);
                }
                UiAction::OpenImage { title, bytes } => {
                    if let Some((handle, dimensions)) = ui_tree::cached_image_for_bytes(&bytes) {
                        self.lightbox = Some(LightboxState {
                            title,
                            handle,
                            dimensions,
                        });
                    }
                }
                UiAction::OpenIntroAcceptModal {
                    invite_id,
                    introducer_name,
                    subject_address,
                    subject_display_name,
                    note,
                } => {
                    self.onboarding.online_accept = Some(PendingOnlineAccept {
                        invite_id,
                        introducer_name,
                        subject_address,
                        local_name: subject_display_name,
                        note,
                        intro_policy: IntroPolicy::Off, // Default Off for online introductions!
                    });
                }
                UiAction::IgnoreIntro(invite_id) => {
                    let out = self.node.ignore_introduction(invite_id);
                    if !out.ok {
                        self.last_error = out.error_message;
                    }
                    self.refresh_weaves();
                }
                UiAction::OpenWeave(wid) => {
                    self.select_weave(wid);
                }
                UiAction::OpenDocumentReader {
                    item_handle,
                    doc_id,
                } => {
                    self.open_document_reader(item_handle, doc_id);
                }
                UiAction::OpenCitation {
                    target_id,
                    item_handle,
                } => {
                    let (base_id, frag_opt) = match target_id.split_once('#') {
                        Some((b, f)) if !f.trim().is_empty() => {
                            (b.to_string(), Some(f.trim().to_string()))
                        }
                        Some((b, _)) => (b.to_string(), None),
                        None => (target_id.clone(), None),
                    };
                    let key = item_handle.clone().unwrap_or_else(|| base_id.clone());
                    let _ = self.node.ensure_document_synced(key.clone());
                    let tree_opt = self
                        .node
                        .inspect_item_by_handle_or_id(key)
                        .or_else(|| self.node.inspect_item_by_handle_or_id(base_id.clone()));
                    if let Some(ref tree) = tree_opt {
                        if let Some(UiKind::Document { ref anchors, .. }) =
                            tree.nodes.get(tree.root as usize).map(|n| &n.kind)
                        {
                            let target_block_idx = frag_opt.as_deref().and_then(|frag| {
                                subverse_core::markdown_doc::resolve_md_anchor(anchors, frag)
                            });
                            self.open_document_reader(item_handle, base_id);
                            if let (Some(anchor), Some(opened)) =
                                (frag_opt, self.doc_reader.as_ref())
                            {
                                if let Some(block_idx) = target_block_idx {
                                    let scroll_id = DocScope::Reader.scrollable_id();
                                    let widget_id = md_anchor_container_id(
                                        DocScope::Reader,
                                        &opened.doc_id,
                                        block_idx,
                                    );
                                    self.status_note = None;
                                    return iced::advanced::widget::operate(
                                        FindDocAnchorOffset::new(
                                            scroll_id.clone().into(),
                                            widget_id.into(),
                                        ),
                                    )
                                    .then(move |offset_opt| {
                                        if let Some(y) = offset_opt {
                                            scrollable::scroll_to(
                                                scroll_id.clone(),
                                                scrollable::AbsoluteOffset { x: 0.0, y },
                                            )
                                        } else {
                                            Task::none()
                                        }
                                    });
                                }
                                self.status_note = Some(format!(
                                    "Section #{anchor} not found in document"
                                ));
                            } else {
                                self.status_note = None;
                                return scrollable::scroll_to(
                                    DocScope::Reader.scrollable_id(),
                                    scrollable::AbsoluteOffset { x: 0.0, y: 0.0 },
                                );
                            }
                            return Task::none();
                        }
                    }
                    if tree_opt.is_none()
                        && base_id
                            .get(..5)
                            .is_some_and(|p| p.eq_ignore_ascii_case("wiki:"))
                    {
                        self.status_note =
                            Some(format!("Page '{base_id}' not found in dataset"));
                        return Task::none();
                    }
                    let view = self.node.inspect_item_relations(base_id);
                    self.relations_modal = Some(RelationsModalState {
                        view,
                        target_tree: tree_opt,
                    });
                }
                UiAction::OpenRelationsModal {
                    target_id,
                    target_title,
                } => {
                    let target_tree = self.node.inspect_item_by_handle_or_id(target_id.clone());
                    let mut view = self.node.inspect_item_relations(target_id.clone());
                    if view.target_title == target_id && !target_title.trim().is_empty() {
                        view.target_title = target_title;
                    }
                    self.relations_modal = Some(RelationsModalState { view, target_tree });
                }
                UiAction::StartRespond {
                    item_handle,
                    summary,
                } => {
                    if self
                        .response_draft
                        .as_ref()
                        .is_some_and(|d| d.target_handle == item_handle)
                    {
                        self.response_draft = None;
                    } else {
                        let targets = self.node.response_targets_for_handle(
                            item_handle.clone(),
                            self.active_weave_id.clone(),
                        );
                        self.response_draft = Some(ResponseDraftState {
                            target_handle: item_handle,
                            target_summary: summary,
                            targets,
                            selected_idx: 0,
                            text: String::new(),
                            error: None,
                        });
                    }
                }
                UiAction::RespondDraftChanged(txt) => {
                    return self.update(Message::ResponseDraftChanged(txt));
                }
                UiAction::RespondSelectTarget(idx) => {
                    return self.update(Message::SelectResponseTarget(idx));
                }
                UiAction::RespondSubmitText => {
                    return self.update(Message::SubmitTextResponse);
                }
                UiAction::RespondSubmitStackTos => {
                    return self.update(Message::SubmitStackTosResponse);
                }
                UiAction::RespondCancel => {
                    return self.update(Message::CancelResponseDraft);
                }
                UiAction::ToggleAudioPlay {
                    audio_id,
                    item_handle,
                    duration_ms,
                } => {
                    if let Some(rec) = self.voice_recorder.take() {
                        let _ = rec.stop();
                    }
                    let active_same = self
                        .audio_player
                        .active_view()
                        .is_some_and(|a| a.audio_id == audio_id);
                    let bytes = if active_same {
                        Vec::new()
                    } else {
                        let lookup = item_handle.unwrap_or_else(|| audio_id.clone());
                        match self.node.read_audio_bytes(lookup) {
                            Some(b) => b,
                            None => {
                                self.last_error = Some(
                                    "Audio stream is not synced locally yet (or key is withheld)."
                                        .to_string(),
                                );
                                return Task::none();
                            }
                        }
                    };
                    if let Err(e) = self.audio_player.play_or_toggle(audio_id, bytes, duration_ms) {
                        self.last_error = Some(e);
                    } else {
                        self.last_error = None;
                    }
                }
                UiAction::SeekAudio {
                    audio_id,
                    item_handle,
                    duration_ms,
                    fraction,
                } => {
                    if let Some(rec) = self.voice_recorder.take() {
                        let _ = rec.stop();
                    }
                    let active_same = self
                        .audio_player
                        .active_view()
                        .is_some_and(|a| a.audio_id == audio_id);
                    let bytes_opt = if active_same {
                        None
                    } else {
                        self.node
                            .read_audio_bytes(item_handle.unwrap_or_else(|| audio_id.clone()))
                    };
                    if let Err(e) = self
                        .audio_player
                        .seek_fraction(audio_id, bytes_opt, duration_ms, fraction)
                    {
                        self.last_error = Some(e);
                    } else {
                        self.last_error = None;
                    }
                }
                UiAction::CycleAudioSpeed => {
                    self.audio_player.cycle_speed();
                }
                UiAction::JumpToDocAnchor {
                    scope,
                    doc_id,
                    anchor,
                    target_block_idx,
                } => {
                    if let Some(block_idx) = target_block_idx {
                        let scroll_id = scope.scrollable_id();
                        let target_id = md_anchor_container_id(scope, &doc_id, block_idx);
                        self.status_note = None;
                        return iced::advanced::widget::operate(FindDocAnchorOffset::new(
                            scroll_id.clone().into(),
                            target_id.into(),
                        ))
                        .then(move |offset_opt| {
                            if let Some(y) = offset_opt {
                                scrollable::scroll_to(
                                    scroll_id.clone(),
                                    scrollable::AbsoluteOffset { x: 0.0, y },
                                )
                            } else {
                                Task::none()
                            }
                        });
                    } else {
                        self.status_note =
                            Some(format!("Section #{anchor} not found in document"));
                    }
                }
                UiAction::CopyExternalUrl(url) => {
                    self.status_note = Some(format!(
                        "Copied external link to clipboard (browser never opened): {url}"
                    ));
                    return iced::clipboard::write(url);
                }
                UiAction::CopyCodeBlock(code) => {
                    self.status_note = Some("Copied code block to clipboard".to_string());
                    return iced::clipboard::write(code);
                }
                UiAction::IdBadge(action) => {
                    return self.handle_id_badge_action(action);
                }
                UiAction::OpenIdentityProfile(addr) => {
                    self.open_identity_profile_modal(addr);
                }
                UiAction::InspectIdentityResolution { signer_id } => {
                    self.identity_resolution_modal = Some(
                        self.node
                            .explain_identity_resolution(signer_id, self.active_weave_id.clone()),
                    );
                }
                UiAction::Map(map_act) => match map_act {
                    crate::map_widget::MapUiAction::SetCamera {
                        map_id,
                        center_lat,
                        center_lon,
                        zoom,
                        width_px,
                        height_px,
                    } => {
                        let m_cnt = self
                            .find_map_defaults_in_ui(&map_id)
                            .map(|(_, _, _, cnt)| cnt)
                            .unwrap_or(1);
                        let entry = self.map_states.entry(map_id).or_insert_with(|| {
                            crate::map_widget::DesktopMapViewState {
                                center_lat,
                                center_lon,
                                zoom,
                                user_moved_camera: true,
                                selected_marker_id: None,
                                width_px,
                                height_px,
                                last_marker_count: m_cnt,
                            }
                        });
                        entry.center_lat = center_lat;
                        entry.center_lon = center_lon;
                        entry.zoom = zoom;
                        entry.user_moved_camera = true;
                        entry.width_px = width_px;
                        entry.height_px = height_px;
                        entry.last_marker_count = m_cnt;
                        crate::map_widget::arm_map_convergence();
                    }
                    crate::map_widget::MapUiAction::FitBounds {
                        map_id,
                        center_lat,
                        center_lon,
                        zoom,
                        width_px,
                        height_px,
                    } => {
                        let m_cnt = self
                            .find_map_defaults_in_ui(&map_id)
                            .map(|(_, _, _, cnt)| cnt)
                            .unwrap_or(1);
                        let entry = self.map_states.entry(map_id).or_insert_with(|| {
                            crate::map_widget::DesktopMapViewState {
                                center_lat,
                                center_lon,
                                zoom,
                                user_moved_camera: false,
                                selected_marker_id: None,
                                width_px,
                                height_px,
                                last_marker_count: m_cnt,
                            }
                        });
                        entry.center_lat = center_lat;
                        entry.center_lon = center_lon;
                        entry.zoom = zoom;
                        entry.user_moved_camera = false;
                        entry.width_px = width_px;
                        entry.height_px = height_px;
                        entry.last_marker_count = m_cnt;
                        crate::map_widget::arm_map_convergence();
                    }
                    crate::map_widget::MapUiAction::SelectMarker { map_id, marker_id } => {
                        if let Some(entry) = self.map_states.get_mut(&map_id) {
                            entry.selected_marker_id = marker_id;
                        } else {
                            let (c_lat, c_lon, c_z, m_cnt) = self
                                .find_map_defaults_in_ui(&map_id)
                                .unwrap_or((20.0, 0.0, 2.0, 1));
                            self.map_states.insert(
                                map_id,
                                crate::map_widget::DesktopMapViewState {
                                    center_lat: c_lat,
                                    center_lon: c_lon,
                                    zoom: c_z,
                                    user_moved_camera: false,
                                    selected_marker_id: marker_id,
                                    width_px: 720,
                                    height_px: 320,
                                    last_marker_count: m_cnt,
                                },
                            );
                        }
                    }
                    crate::map_widget::MapUiAction::ToggleExpand { map_id } => {
                        self.expanded_map_id = map_id;
                        if self.expanded_map_id.is_some() {
                            crate::map_widget::arm_map_convergence();
                        }
                    }
                    crate::map_widget::MapUiAction::CopyCoordinates(coords) => {
                        self.status_note = Some(format!("Copied coordinates: {coords}"));
                        return iced::clipboard::write(coords);
                    }
                },
                UiAction::FocusScope { target_id } => {
                    if let Some(wid) = self.active_weave_id.clone() {
                        self.node.set_weave_focus(wid, Some(target_id));
                        self.refresh_weaves();
                    }
                }
            },

            Message::CloseLightbox => {
                if self.identity_overlay_modal.is_some() {
                    self.identity_overlay_modal = None;
                } else if self.identity_resolution_modal.is_some() {
                    self.identity_resolution_modal = None;
                } else if self.peek_id.is_some() {
                    self.peek_id = None;
                } else if self.lightbox.is_some() {
                    self.lightbox = None;
                } else if self.response_draft.is_some() {
                    self.response_draft = None;
                } else if self.relations_modal.is_some() {
                    self.relations_modal = None;
                } else if self.doc_reader.is_some() {
                    self.doc_reader = None;
                } else if self.expanded_map_id.is_some() {
                    self.expanded_map_id = None;
                } else {
                    self.onboarding.qr_modal_open = false;
                    self.onboarding.online_accept = None;
                    self.stack_drag = None;
                    self.weave_drop_target = None;
                }
            }

            Message::OpenDocComposer => {
                self.doc_composer = Some(DocComposerState {
                    title: String::new(),
                    summary: String::new(),
                    body: text_editor::Content::new(),
                    split_preview: true,
                    preview_tree: Some(self.node.preview_markdown_draft(
                        String::new(),
                        String::new(),
                        String::new(),
                    )),
                    error: None,
                });
            }

            Message::CloseDocComposer => {
                self.doc_composer = None;
            }

            Message::DocComposerTitleChanged(v) => {
                if let Some(ref mut comp) = self.doc_composer {
                    comp.title = v;
                    comp.error = None;
                }
                self.refresh_doc_composer_preview();
            }

            Message::DocComposerSummaryChanged(v) => {
                if let Some(ref mut comp) = self.doc_composer {
                    comp.summary = v;
                }
                self.refresh_doc_composer_preview();
            }

            Message::DocComposerEditorAction(action) => {
                if let Some(ref mut comp) = self.doc_composer {
                    comp.body.perform(action);
                    comp.error = None;
                }
                self.refresh_doc_composer_preview();
            }

            Message::DocComposerInsertSnippet(snippet) => {
                if let Some(ref mut comp) = self.doc_composer {
                    comp.body
                        .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                            Arc::new(snippet),
                        )));
                    comp.error = None;
                }
                self.refresh_doc_composer_preview();
            }

            Message::DocComposerTogglePreview => {
                if let Some(ref mut comp) = self.doc_composer {
                    comp.split_preview = !comp.split_preview;
                }
                self.refresh_doc_composer_preview();
            }

            Message::SaveDocumentToStack => {
                let draft_opt = self
                    .doc_composer
                    .as_ref()
                    .map(|c| (c.title.clone(), c.summary.clone(), c.body.text()));
                if let Some((title, summary, body)) = draft_opt {
                    let out = self.node.create_document_to_stack(title.clone(), summary, body);
                    if out.ok {
                        self.doc_composer = None;
                        self.last_error = None;
                        self.selected_slot = 0;
                        self.status_note = Some(format!("Saved Document '{}' onto Stack (ToS)", title.trim()));
                        self.refresh_stack_and_suggestions();
                        self.refresh_weaves();
                    } else if let Some(ref mut c) = self.doc_composer {
                        c.error = out.error_message;
                    }
                }
            }

            Message::CloseDocReader => {
                self.doc_reader = None;
            }

            Message::DocReaderBack => {
                if let Some(mut dr) = self.doc_reader.take() {
                    if let Some((prev_handle, prev_doc_id)) = dr.history.pop() {
                        self.open_document_reader_with_history(
                            prev_handle,
                            prev_doc_id,
                            dr.history,
                        );
                        self.status_note = None;
                        return scrollable::scroll_to(
                            DocScope::Reader.scrollable_id(),
                            scrollable::AbsoluteOffset { x: 0.0, y: 0.0 },
                        );
                    }
                }
            }

            Message::CloseRelationsModal => {
                self.relations_modal = None;
            }

            Message::SelectResponseTarget(idx) => {
                if let Some(ref mut d) = self.response_draft {
                    if idx < d.targets.len() {
                        d.selected_idx = idx;
                        d.error = None;
                    }
                }
            }

            Message::ResponseDraftChanged(v) => {
                if let Some(ref mut d) = self.response_draft {
                    d.text = v;
                    d.error = None;
                }
            }

            Message::SubmitTextResponse => {
                self.submit_response_draft(None);
            }

            Message::SubmitStackTosResponse => {
                self.submit_response_draft(Some(0));
            }

            Message::CancelResponseDraft => {
                self.response_draft = None;
            }

            Message::ToggleWeaveDocExpand(wid) => {
                if !self.expanded_doc_weaves.remove(&wid) {
                    self.expanded_doc_weaves.insert(wid);
                }
            }

            Message::StartVoiceRecording => {
                // Single-player lockout: stop any playing clip before capturing microphone input.
                self.audio_player.stop();
                match VoiceRecorder::start() {
                    Ok(rec) => {
                        self.voice_recorder = Some(rec);
                        self.last_error = None;
                        self.status_note = Some("Recording voice note…".to_string());
                    }
                    Err(e) => {
                        self.last_error = Some(e);
                    }
                }
            }

            Message::StopVoiceRecording => {
                if let Some(rec) = self.voice_recorder.take() {
                    let (sample_rate, pcm) = rec.stop();
                    let out = self.node.ingest_voice_note_pcm(
                        "Voice Note".to_string(),
                        sample_rate,
                        pcm,
                    );
                    if out.ok {
                        self.last_error = None;
                        self.selected_slot = 0;
                        self.status_note = Some("Saved Voice Note onto Stack (ToS)".to_string());
                    } else {
                        self.last_error = out.error_message;
                    }
                    self.refresh_stack_and_suggestions();
                    self.refresh_weaves();
                }
            }

            Message::CancelVoiceRecording => {
                if let Some(rec) = self.voice_recorder.take() {
                    let _ = rec.stop();
                    self.status_note = Some("Canceled voice recording".to_string());
                }
            }

            Message::AudioTick => {
                self.audio_player.tick();
            }

            Message::PickImageFile { send_to_weave } => {
                return Task::perform(
                    async move {
                        let out = tokio::task::spawn_blocking(|| {
                            std::process::Command::new("zenity")
                                .args([
                                    "--file-selection",
                                    "--title=Select Image for Subverse",
                                    "--file-filter=Images | *.png *.jpg *.jpeg *.webp *.gif *.bmp",
                                ])
                                .output()
                        })
                        .await;
                        match out {
                            Ok(Ok(o)) if o.status.success() => {
                                let raw = String::from_utf8_lossy(&o.stdout).trim().to_string();
                                if raw.is_empty() {
                                    (None, None)
                                } else {
                                    (Some(PathBuf::from(raw)), None)
                                }
                            }
                            Ok(Ok(o)) if o.status.code() == Some(1) => (None, None),
                            Ok(Ok(o)) => (
                                None,
                                Some(format!(
                                    "Image picker failed (exit {:?}): {}",
                                    o.status.code(),
                                    String::from_utf8_lossy(&o.stderr).trim()
                                )),
                            ),
                            Ok(Err(e)) => (
                                None,
                                Some(format!(
                                    "Could not launch 'zenity' file picker ({e}) — drop an image file onto the window instead."
                                )),
                            ),
                            Err(e) => (None, Some(format!("Image picker task failed: {e}"))),
                        }
                    },
                    move |(path, error)| Message::ImageFilePicked {
                        path,
                        error,
                        send_to_weave: send_to_weave.clone(),
                    },
                );
            }

            Message::ImageFilePicked {
                path,
                error,
                send_to_weave,
            } => {
                if let Some(err) = error {
                    self.last_error = Some(err);
                } else if let Some(p) = path {
                    self.ingest_image_from_path(&p, send_to_weave);
                }
            }

            Message::ImageFileDropped(path) => {
                let target_weave = self
                    .active_weave_summary()
                    .filter(|w| w.has_local_input)
                    .map(|w| w.weave_id.clone());
                self.ingest_file_from_path(&path, target_weave);
            }

            Message::PickAnyFile { send_to_weave } => {
                return Task::perform(
                    async move {
                        let out = tokio::task::spawn_blocking(|| {
                            std::process::Command::new("zenity")
                                .args(["--file-selection", "--title=Attach File to Subverse"])
                                .output()
                        })
                        .await;
                        match out {
                            Ok(Ok(o)) if o.status.success() => {
                                let raw = String::from_utf8_lossy(&o.stdout).trim().to_string();
                                if raw.is_empty() {
                                    (None, None)
                                } else {
                                    (Some(PathBuf::from(raw)), None)
                                }
                            }
                            Ok(Ok(o)) if o.status.code() == Some(1) => (None, None),
                            Ok(Ok(o)) => (
                                None,
                                Some(format!(
                                    "File picker failed (exit {:?}): {}",
                                    o.status.code(),
                                    String::from_utf8_lossy(&o.stderr).trim()
                                )),
                            ),
                            Ok(Err(e)) => (
                                None,
                                Some(format!(
                                    "Could not launch 'zenity' file picker ({e}) — drag & drop any file onto the window instead."
                                )),
                            ),
                            Err(e) => (None, Some(format!("File picker task failed: {e}"))),
                        }
                    },
                    move |(path, error)| Message::AnyFilePicked {
                        path,
                        error,
                        send_to_weave: send_to_weave.clone(),
                    },
                );
            }

            Message::AnyFilePicked {
                path,
                error,
                send_to_weave,
            } => {
                if let Some(err) = error {
                    self.last_error = Some(err);
                } else if let Some(p) = path {
                    self.ingest_file_from_path(&p, send_to_weave);
                }
            }

            Message::FileOpenFinished { filename, result } => match result {
                Ok(exported_path) => {
                    self.last_error = None;
                    self.status_note = Some(format!(
                        "Opened read-only '{filename}' ({exported_path})"
                    ));
                }
                Err(err) => {
                    self.last_error = Some(err);
                }
            },

            Message::FileSaveFinished { filename, result } => match result {
                Ok(Some(saved_path)) => {
                    self.last_error = None;
                    self.status_note = Some(format!(
                        "Saved writable copy '{filename}' -> {saved_path}"
                    ));
                }
                Ok(None) => {
                    self.status_note = Some(format!("Canceled saving '{filename}'"));
                }
                Err(err) => {
                    self.last_error = Some(err);
                }
            },

            Message::EntropyKeyPress(key_desc) => {
                let ns = self.onboarding.started_instant.elapsed().as_nanos() as u64;
                self.onboarding.status = self
                    .node
                    .record_user_entropy(key_desc.into_bytes(), ns);
            }

            Message::OpenIntroduceModal => {
                self.refresh_personas();
                let choice = IntroIdentityChoice::Existing {
                    root_address: self.active_persona.root_address.clone(),
                };
                self.onboarding.qr_identity_choice = choice.clone();
                self.onboarding.qr_new_persona_name.clear();
                self.onboarding.qr_new_persona_glyph = "🙂".to_string();
                self.onboarding.qr_error = None;
                self.onboarding.qr_modal_open = true;
                match self.node.start_qr_introduction_as(choice) {
                    Ok(st) => self.onboarding.sync_qr_stage(st),
                    Err(msg) => {
                        self.onboarding.qr_error = Some(msg.clone());
                        self.onboarding.sync_qr_stage(subverse_core::QrIntroStage::Failed {
                            message: msg,
                        });
                    }
                }
            }

            Message::OpenBrokerIntroModal(preselect) => {
                self.trusted_contacts = self.node.trusted_contacts();
                self.open_drawer = None;
                self.onboarding.broker_intro = BrokerIntroModalState {
                    open: true,
                    party_a_address: preselect,
                    ..Default::default()
                };
            }

            Message::SetContactIntroPolicy(policy) => {
                if let Some(ref wid) = self.active_weave_id {
                    let out = self
                        .node
                        .update_contact_trust(wid.clone(), String::new(), policy);
                    if !out.ok {
                        self.last_error = out.error_message;
                    } else {
                        self.active_provenance = self.node.contact_provenance(wid.clone());
                        self.trusted_contacts = self.node.trusted_contacts();
                    }
                }
            }

            Message::OpenNotificationWeave(wid) => {
                self.select_weave(wid);
            }

            Message::DismissNotification => {
                self.active_notification = None;
            }

            Message::VcardFilePicked { path, error } => {
                if let Some(err) = error {
                    self.onboarding.error = Some(err);
                } else if let Some(p) = path {
                    match std::fs::read_to_string(&p) {
                        Ok(raw_vcf) => {
                            let draft = self.node.parse_vcard_for_profile(raw_vcf);
                            self.onboarding.apply_vcard_draft(draft);
                            self.onboarding.error = None;
                        }
                        Err(e) => {
                            self.onboarding.error =
                                Some(format!("Failed reading {}: {e}", p.display()));
                        }
                    }
                }
            }

            Message::AvatarFilePicked { path, error } => {
                if let Some(err) = error {
                    self.onboarding.error = Some(err);
                } else if let Some(p) = path {
                    match std::fs::read(&p) {
                        Ok(raw_bytes) => {
                            if let Ok(img) = ::image::load_from_memory(&raw_bytes) {
                                let thumb = img.resize(512, 512, ::image::imageops::FilterType::Lanczos3);
                                let mut buf = Vec::new();
                                let mut cur = std::io::Cursor::new(&mut buf);
                                if thumb.write_to(&mut cur, ::image::ImageOutputFormat::Jpeg(88)).is_ok() {
                                    let fname = p
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("avatar.jpg")
                                        .to_string();
                                    self.onboarding.avatar_preview =
                                        Some(iced_image::Handle::from_bytes(buf.clone()));
                                    self.onboarding.avatar_upload = Some(AvatarUpload {
                                        file_name: fname,
                                        mime_type: "image/jpeg".to_string(),
                                        width: thumb.width(),
                                        height: thumb.height(),
                                        bytes: buf,
                                    });
                                    self.onboarding.profile_avatar_cleared = false;
                                    self.onboarding.error = None;
                                }
                            } else {
                                self.onboarding.error =
                                    Some("Unsupported avatar image format.".to_string());
                            }
                        }
                        Err(e) => {
                            self.onboarding.error =
                                Some(format!("Failed reading {}: {e}", p.display()));
                        }
                    }
                }
            }

            Message::Onboarding(act) => match act {
                OnboardingAction::ChooseCreateNew => {
                    self.onboarding.welcome_choice = WelcomeChoice::CollectingEntropy;
                    self.onboarding.error = None;
                }
                OnboardingAction::ChooseRestore => {
                    self.onboarding.welcome_choice = WelcomeChoice::RestoringMnemonic;
                    self.onboarding.error = None;
                }
                OnboardingAction::BackToLanding => {
                    if self.onboarding.welcome_choice == WelcomeChoice::PairingNewDevice {
                        self.node.cancel_device_pairing();
                        self.onboarding.sync_pair_stage(PairDeviceStage::Idle);
                    }
                    self.onboarding.welcome_choice = WelcomeChoice::Landing;
                    self.onboarding.error = None;
                }
                OnboardingAction::ChoosePairDevice => {
                    self.onboarding.welcome_choice = WelcomeChoice::PairingNewDevice;
                    self.onboarding.error = None;
                    let st = self.node.start_pair_new_device();
                    self.onboarding.sync_pair_stage(st);
                }
                OnboardingAction::EntropySwirl => {
                    let ns = self.onboarding.started_instant.elapsed().as_nanos() as u64;
                    self.onboarding.status = self
                        .node
                        .record_user_entropy(ns.to_le_bytes().to_vec(), ns);
                }
                OnboardingAction::GenerateSeed => {
                    let out = self.node.generate_onboarding_seed();
                    if out.ok {
                        self.onboarding.error = None;
                        self.onboarding.backup_quiz_step = false;
                        self.onboarding.backup_quiz_failed = false;
                        self.onboarding.accept_lost_key_risk = false;
                        self.onboarding.quiz_word_a.clear();
                        self.onboarding.quiz_word_b.clear();
                        self.onboarding.status = self.node.onboarding_status();
                    } else {
                        self.onboarding.error = out.error_message;
                    }
                }
                OnboardingAction::ProceedToBackupQuiz => {
                    self.onboarding.backup_quiz_step = true;
                    self.onboarding.backup_quiz_failed = false;
                    self.onboarding.accept_lost_key_risk = false;
                    self.onboarding.quiz_word_a.clear();
                    self.onboarding.quiz_word_b.clear();
                    self.onboarding.error = None;
                }
                OnboardingAction::BackToBackupWords => {
                    self.onboarding.backup_quiz_step = false;
                    self.onboarding.backup_quiz_failed = false;
                    self.onboarding.accept_lost_key_risk = false;
                    self.onboarding.error = None;
                }
                OnboardingAction::RevealBackupRiskEscape => {
                    self.onboarding.backup_quiz_failed = true;
                }
                OnboardingAction::AcceptLostKeyRiskToggled(v) => {
                    self.onboarding.accept_lost_key_risk = v;
                }
                OnboardingAction::SkipBackupAcceptingRisk => {
                    if !self.onboarding.accept_lost_key_risk {
                        return Task::none();
                    }
                    let out = self.node.skip_seed_backup_accepting_risk();
                    if out.ok {
                        self.onboarding.error = None;
                        self.onboarding.backup_quiz_step = false;
                        self.onboarding.backup_quiz_failed = false;
                        self.onboarding.accept_lost_key_risk = false;
                        self.onboarding.quiz_word_a.clear();
                        self.onboarding.quiz_word_b.clear();
                        self.onboarding.status = self.node.onboarding_status();
                        self.identity = self.node.public_identity();
                    } else {
                        self.onboarding.error = out.error_message;
                    }
                }
                OnboardingAction::QuizWordAChanged(v) => {
                    self.onboarding.quiz_word_a = v;
                }
                OnboardingAction::QuizWordBChanged(v) => {
                    self.onboarding.quiz_word_b = v;
                }
                OnboardingAction::ConfirmBackup => {
                    let out = self.node.confirm_seed_backup(
                        self.onboarding.quiz_word_a.clone(),
                        self.onboarding.quiz_word_b.clone(),
                    );
                    if out.ok {
                        self.onboarding.error = None;
                        self.onboarding.backup_quiz_step = false;
                        self.onboarding.backup_quiz_failed = false;
                        self.onboarding.accept_lost_key_risk = false;
                        self.onboarding.quiz_word_a.clear();
                        self.onboarding.quiz_word_b.clear();
                        self.onboarding.status = self.node.onboarding_status();
                        self.identity = self.node.public_identity();
                    } else {
                        self.onboarding.backup_quiz_failed = true;
                        self.onboarding.error = out.error_message;
                    }
                }
                OnboardingAction::RestorePhraseChanged(v) => {
                    let trailing = if v.ends_with(char::is_whitespace) {
                        ""
                    } else {
                        v.split_whitespace().last().unwrap_or("")
                    };
                    self.onboarding.restore_suggestions = if trailing.is_empty() {
                        Vec::new()
                    } else {
                        self.node.suggest_mnemonic_words(trailing.to_string(), 6)
                    };
                    self.onboarding.restore_phrase = v;
                }
                OnboardingAction::RestorePassphraseChanged(v) => {
                    self.onboarding.restore_passphrase = v;
                }
                OnboardingAction::ApplySuggestedWord(word) => {
                    let mut parts: Vec<&str> =
                        self.onboarding.restore_phrase.split_whitespace().collect();
                    if !parts.is_empty()
                        && !self.onboarding.restore_phrase.ends_with(char::is_whitespace)
                    {
                        parts.pop();
                    }
                    let mut next = parts.join(" ");
                    if !next.is_empty() {
                        next.push(' ');
                    }
                    next.push_str(&word);
                    next.push(' ');
                    self.onboarding.restore_phrase = next;
                    self.onboarding.restore_suggestions.clear();
                }
                OnboardingAction::SubmitRestore => {
                    let out = self.node.restore_from_mnemonic(
                        self.onboarding.restore_phrase.clone(),
                        self.onboarding.restore_passphrase.clone(),
                    );
                    if out.ok {
                        self.onboarding.restore_phrase.clear();
                        self.onboarding.restore_passphrase.clear();
                        self.onboarding.error = None;
                        self.onboarding.status = self.node.onboarding_status();
                        self.identity = self.node.public_identity();
                        self.refresh_stack_and_suggestions();
                        self.refresh_weaves();
                    } else {
                        self.onboarding.error = out.error_message;
                    }
                }
                OnboardingAction::PickVcardFile => {
                    return Task::perform(
                        async move {
                            let out = tokio::task::spawn_blocking(|| {
                                std::process::Command::new("zenity")
                                    .args([
                                        "--file-selection",
                                        "--title=Select Contact vCard (.vcf)",
                                        "--file-filter=vCard | *.vcf",
                                    ])
                                    .output()
                            })
                            .await;
                            match out {
                                Ok(Ok(o)) if o.status.success() => {
                                    let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                                    (if s.is_empty() { None } else { Some(PathBuf::from(s)) }, None)
                                }
                                Ok(Ok(o)) if o.status.code() == Some(1) => (None, None),
                                _ => (None, Some("Could not open vCard picker.".to_string())),
                            }
                        },
                        |(path, error)| Message::VcardFilePicked { path, error },
                    );
                }
                OnboardingAction::PickAvatarFile => {
                    return Task::perform(
                        async move {
                            let out = tokio::task::spawn_blocking(|| {
                                std::process::Command::new("zenity")
                                    .args([
                                        "--file-selection",
                                        "--title=Select Profile Photo",
                                        "--file-filter=Images | *.png *.jpg *.jpeg *.webp",
                                    ])
                                    .output()
                            })
                            .await;
                            match out {
                                Ok(Ok(o)) if o.status.success() => {
                                    let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                                    (if s.is_empty() { None } else { Some(PathBuf::from(s)) }, None)
                                }
                                Ok(Ok(o)) if o.status.code() == Some(1) => (None, None),
                                _ => (None, Some("Could not open image picker.".to_string())),
                            }
                        },
                        |(path, error)| Message::AvatarFilePicked { path, error },
                    );
                }
                OnboardingAction::ClearAvatar => {
                    self.onboarding.avatar_upload = None;
                    self.onboarding.avatar_preview = None;
                    self.onboarding.profile_avatar_cleared = true;
                }
                OnboardingAction::DisplayNameChanged(v) => {
                    self.onboarding.profile_display_name = v;
                }
                OnboardingAction::ProfileGlyphChanged(g) => {
                    self.onboarding.profile_avatar_glyph = g;
                }
                OnboardingAction::BioChanged(v) => {
                    self.onboarding.profile_bio = v;
                }
                OnboardingAction::FieldValueChanged(idx, val) => {
                    if let Some(f) = self.onboarding.profile_fields.get_mut(idx) {
                        f.value = val;
                    }
                }
                OnboardingAction::FieldPublicToggled(idx, pub_flag) => {
                    if let Some(f) = self.onboarding.profile_fields.get_mut(idx) {
                        f.publish_public = pub_flag;
                    }
                }
                OnboardingAction::AddContactField(kind) => {
                    let lbl = match kind {
                        ProfileFieldKind::Phone => "Phone",
                        ProfileFieldKind::Email => "Email",
                        ProfileFieldKind::Organization => "Organization",
                        ProfileFieldKind::Address => "Address",
                    };
                    self.onboarding.profile_fields.push(ProfileFieldItem {
                        kind,
                        label: lbl.to_string(),
                        value: String::new(),
                        publish_public: false,
                    });
                }
                OnboardingAction::CloseProfileModal => {
                    self.onboarding.profile_modal_open = false;
                    self.onboarding.error = None;
                }
                OnboardingAction::CompleteProfile => {
                    if self.onboarding.status.stage != OnboardingStage::Ready {
                        let out = self.node.complete_profile_setup(
                            self.onboarding.profile_display_name.clone(),
                            self.onboarding.profile_bio.clone(),
                            self.onboarding.profile_fields.clone(),
                            self.onboarding.avatar_upload.clone(),
                            None,
                        );
                        if out.ok {
                            self.onboarding.error = None;
                            self.onboarding.status = self.node.onboarding_status();
                            self.identity = self.node.public_identity();
                            self.refresh_stack_and_suggestions();
                            self.refresh_weaves();
                        } else {
                            self.onboarding.error = out.error_message;
                        }
                    } else if self.onboarding.profile_modal_open {
                        let clean_name = self.onboarding.profile_display_name.trim().to_string();
                        if clean_name.is_empty() {
                            self.onboarding.error =
                                Some("Display Name cannot be empty.".to_string());
                            return Task::none();
                        }
                        let glyph_opt = (!self.onboarding.profile_avatar_glyph.trim().is_empty())
                            .then(|| self.onboarding.profile_avatar_glyph.trim().to_string());
                        if self.onboarding.profile_modal_mode == ProfileModalMode::CreateNew {
                            if let Err(msg) = self
                                .node
                                .create_named_persona(clean_name.clone(), glyph_opt.clone())
                            {
                                self.onboarding.error = Some(msg);
                                return Task::none();
                            }
                        }
                        match self.node.apply_active_persona_profile_patch(
                            subverse_core::PersonaProfilePatch {
                                display_name: Some(clean_name.clone()),
                                avatar_glyph: glyph_opt.clone(),
                                bio: Some(self.onboarding.profile_bio.clone()),
                                checked_fields: Some(self.onboarding.profile_fields.clone()),
                                avatar: self.onboarding.avatar_upload.clone(),
                                clear_avatar: self.onboarding.profile_avatar_cleared,
                                private_shipping_address: None,
                            },
                        ) {
                            Ok(new_ident) => {
                                let created = self.onboarding.profile_modal_mode
                                    == ProfileModalMode::CreateNew;
                                self.onboarding.profile_modal_open = false;
                                self.onboarding.error = None;
                                self.new_persona_form_open = false;
                                self.new_persona_name.clear();
                                self.new_persona_glyph = "🙂".to_string();
                                self.identity = new_ident;
                                self.last_error = None;
                                self.refresh_weaves();
                                self.refresh_stack_and_suggestions();
                                let verb = if created { "Created & sealed" } else { "Updated" };
                                self.status_note = Some(format!(
                                    "{verb} public profile for {}",
                                    self.active_persona.display_name
                                ));
                            }
                            Err(msg) => {
                                self.onboarding.error = Some(msg);
                            }
                        }
                    }
                }
                OnboardingAction::CloseQrModal => {
                    self.node.cancel_qr_introduction();
                    self.onboarding.qr_modal_open = false;
                    self.onboarding.qr_error = None;
                }
                OnboardingAction::CopyQrPayload(payload) => {
                    self.status_note = Some("Copied introduction URI to clipboard".to_string());
                    return iced::clipboard::write(payload);
                }
                OnboardingAction::ScanUriChanged(v) => {
                    self.onboarding.scan_uri_input = v;
                }
                OnboardingAction::SubmitScannedQr => {
                    let choice = match &self.onboarding.qr_identity_choice {
                        IntroIdentityChoice::NewNamed { .. }
                            if !self.onboarding.qr_new_persona_name.trim().is_empty() =>
                        {
                            IntroIdentityChoice::NewNamed {
                                display_name: self.onboarding.qr_new_persona_name.trim().to_string(),
                                avatar_glyph: self.onboarding.qr_new_persona_glyph.trim().to_string(),
                            }
                        }
                        other => other.clone(),
                    };
                    let out = self
                        .node
                        .submit_scanned_qr_as(self.onboarding.scan_uri_input.clone(), choice);
                    if out.ok {
                        self.onboarding.qr_error = None;
                        self.onboarding.sync_qr_stage(self.node.qr_intro_status());
                        self.refresh_weaves();
                    } else {
                        self.onboarding.qr_error = out.error_message;
                    }
                }
                OnboardingAction::QrSelectExistingPersona(root) => {
                    let choice = IntroIdentityChoice::Existing { root_address: root };
                    self.onboarding.qr_identity_choice = choice.clone();
                    match self.node.start_qr_introduction_as(choice) {
                        Ok(st) => {
                            self.onboarding.qr_error = None;
                            self.onboarding.sync_qr_stage(st);
                            self.refresh_weaves();
                        }
                        Err(msg) => self.onboarding.qr_error = Some(msg),
                    }
                }
                OnboardingAction::QrSelectNewNamedMode => {
                    self.onboarding.qr_identity_choice = IntroIdentityChoice::NewNamed {
                        display_name: self.onboarding.qr_new_persona_name.clone(),
                        avatar_glyph: self.onboarding.qr_new_persona_glyph.clone(),
                    };
                    self.onboarding.qr_error = None;
                }
                OnboardingAction::QrNewPersonaNameChanged(v) => {
                    self.onboarding.qr_new_persona_name = v;
                }
                OnboardingAction::QrCreateAndSelectNewNamed => {
                    let choice = IntroIdentityChoice::NewNamed {
                        display_name: self.onboarding.qr_new_persona_name.trim().to_string(),
                        avatar_glyph: self.onboarding.qr_new_persona_glyph.trim().to_string(),
                    };
                    match self.node.start_qr_introduction_as(choice) {
                        Ok(st) => {
                            self.onboarding.qr_error = None;
                            let minted = self.node.active_persona().root_address;
                            self.onboarding.qr_identity_choice =
                                IntroIdentityChoice::Existing { root_address: minted };
                            self.onboarding.qr_new_persona_name.clear();
                            self.onboarding.sync_qr_stage(st);
                            self.refresh_weaves();
                        }
                        Err(msg) => self.onboarding.qr_error = Some(msg),
                    }
                }
                OnboardingAction::QrConfirmNameChanged(v) => {
                    self.onboarding.qr_confirm_name = v;
                }
                OnboardingAction::QrIntroPolicyChanged(pol) => {
                    self.onboarding.qr_intro_policy = pol;
                }
                OnboardingAction::ConfirmQrIntro(session_id) => {
                    let out = self.node.confirm_qr_introduction(
                        session_id,
                        self.onboarding.qr_confirm_name.clone(),
                        self.onboarding.qr_intro_policy,
                    );
                    if out.ok {
                        self.onboarding.qr_modal_open = false;
                        self.onboarding.qr_error = None;
                        self.sidebar_tab = SidebarTab::Weaves;
                        self.refresh_weaves();
                    } else {
                        self.onboarding.qr_error = out.error_message;
                    }
                }
                OnboardingAction::OnlineLocalNameChanged(v) => {
                    if let Some(ref mut p) = self.onboarding.online_accept {
                        p.local_name = v;
                    }
                }
                OnboardingAction::OnlineIntroPolicyChanged(pol) => {
                    if let Some(ref mut p) = self.onboarding.online_accept {
                        p.intro_policy = pol;
                    }
                }
                OnboardingAction::ConfirmOnlineIntro => {
                    if let Some(p) = self.onboarding.online_accept.take() {
                        let out = self.node.accept_introduction(
                            p.invite_id,
                            p.local_name,
                            p.intro_policy,
                        );
                        if !out.ok {
                            self.last_error = out.error_message;
                        }
                        self.refresh_weaves();
                    }
                }
                OnboardingAction::CancelOnlineIntro => {
                    self.onboarding.online_accept = None;
                }
                OnboardingAction::CloseBrokerIntroModal => {
                    self.onboarding.broker_intro = BrokerIntroModalState::default();
                }
                OnboardingAction::BrokerSelectPartyA(addr) => {
                    if self.onboarding.broker_intro.party_b_address.as_deref() == Some(addr.as_str())
                    {
                        self.onboarding.broker_intro.party_b_address = None;
                    }
                    self.onboarding.broker_intro.party_a_address = Some(addr);
                    self.onboarding.broker_intro.awaiting_conflict_choice = false;
                    self.onboarding.broker_intro.conflicts.clear();
                    self.onboarding.broker_intro.conflict_choices.clear();
                    self.onboarding.broker_intro.error = None;
                }
                OnboardingAction::BrokerSelectPartyB(addr) => {
                    if self.onboarding.broker_intro.party_a_address.as_deref() == Some(addr.as_str())
                    {
                        self.onboarding.broker_intro.party_a_address = None;
                    }
                    self.onboarding.broker_intro.party_b_address = Some(addr);
                    self.onboarding.broker_intro.awaiting_conflict_choice = false;
                    self.onboarding.broker_intro.conflicts.clear();
                    self.onboarding.broker_intro.conflict_choices.clear();
                    self.onboarding.broker_intro.error = None;
                }
                OnboardingAction::BrokerNoteChanged(v) => {
                    self.onboarding.broker_intro.note = v;
                }
                OnboardingAction::BrokerSetConflictChoice(party_addr, field_key, use_overlay) => {
                    self.onboarding
                        .broker_intro
                        .conflict_choices
                        .insert((party_addr, field_key), use_overlay);
                }
                OnboardingAction::BrokerCancelConflictStep => {
                    self.onboarding.broker_intro.awaiting_conflict_choice = false;
                    self.onboarding.broker_intro.conflicts.clear();
                    self.onboarding.broker_intro.conflict_choices.clear();
                    self.onboarding.broker_intro.error = None;
                }
                OnboardingAction::SubmitBrokerIntro => {
                    if let (Some(a), Some(b)) = (
                        self.onboarding.broker_intro.party_a_address.clone(),
                        self.onboarding.broker_intro.party_b_address.clone(),
                    ) {
                        let check = self.node.check_intro_conflicts(a.clone(), b.clone());
                        if !check.conflicts.is_empty() {
                            self.onboarding.broker_intro.conflict_choices.clear();
                            for c in &check.conflicts {
                                self.onboarding.broker_intro.conflict_choices.insert(
                                    (c.party_address.clone(), c.field_key.clone()),
                                    false,
                                );
                            }
                            self.onboarding.broker_intro.conflicts = check.conflicts;
                            self.onboarding.broker_intro.awaiting_conflict_choice = true;
                            self.onboarding.broker_intro.error = None;
                        } else {
                            let note = {
                                let t = self.onboarding.broker_intro.note.trim().to_string();
                                (!t.is_empty()).then_some(t)
                            };
                            let out = self.node.introduce_contacts_with_choices(
                                a,
                                b,
                                note,
                                Vec::new(),
                            );
                            if out.ok {
                                self.onboarding.broker_intro = BrokerIntroModalState::default();
                                self.status_note =
                                    Some("🔗 Sent introductions to both contacts".to_string());
                                self.refresh_weaves();
                            } else {
                                self.onboarding.broker_intro.error = out.error_message;
                            }
                        }
                    } else {
                        self.onboarding.broker_intro.error =
                            Some("Select two distinct trusted contacts first.".to_string());
                    }
                }
                OnboardingAction::BrokerConfirmWithChoices => {
                    if let (Some(a), Some(b)) = (
                        self.onboarding.broker_intro.party_a_address.clone(),
                        self.onboarding.broker_intro.party_b_address.clone(),
                    ) {
                        let note = {
                            let t = self.onboarding.broker_intro.note.trim().to_string();
                            (!t.is_empty()).then_some(t)
                        };
                        let choices: Vec<subverse_core::IntroFieldChoice> = self
                            .onboarding
                            .broker_intro
                            .conflict_choices
                            .iter()
                            .map(|((party_address, field_key), &use_overlay)| {
                                subverse_core::IntroFieldChoice {
                                    party_address: party_address.clone(),
                                    field_key: field_key.clone(),
                                    use_overlay,
                                }
                            })
                            .collect();
                        let out = self
                            .node
                            .introduce_contacts_with_choices(a, b, note, choices);
                        if out.ok {
                            self.onboarding.broker_intro = BrokerIntroModalState::default();
                            self.status_note =
                                Some("🔗 Sent introductions to both contacts".to_string());
                            self.refresh_weaves();
                        } else {
                            self.onboarding.broker_intro.error = out.error_message;
                        }
                    }
                }
                OnboardingAction::CopyPairQrPayload(payload) => {
                    self.status_note = Some("Copied device pairing URI to clipboard".to_string());
                    return iced::clipboard::write(payload);
                }
                OnboardingAction::OpenLinkDeviceModal => {
                    let mut st = self.node.device_pair_status();
                    if matches!(
                        st,
                        PairDeviceStage::Completed { .. } | PairDeviceStage::Failed { .. }
                    ) {
                        self.node.cancel_device_pairing();
                        st = PairDeviceStage::Idle;
                    }
                    self.onboarding.pair_modal_open = true;
                    self.onboarding.pair_error = None;
                    self.onboarding.sync_pair_stage(st);
                }
                OnboardingAction::CloseLinkDeviceModal => {
                    self.node.cancel_device_pairing();
                    self.onboarding.pair_modal_open = false;
                    self.onboarding.pair_uri_input.clear();
                    self.onboarding.pair_error = None;
                    self.onboarding.sync_pair_stage(PairDeviceStage::Idle);
                }
                OnboardingAction::PairUriChanged(v) => {
                    self.onboarding.pair_uri_input = v;
                }
                OnboardingAction::SubmitPairUri => {
                    let out = self
                        .node
                        .submit_scanned_pair_qr(self.onboarding.pair_uri_input.clone());
                    if out.ok {
                        self.onboarding.pair_error = None;
                        self.onboarding.sync_pair_stage(self.node.device_pair_status());
                    } else {
                        self.onboarding.pair_error = out.error_message;
                    }
                }
                OnboardingAction::ConfirmDevicePair(session_id) => {
                    let out = self.node.confirm_device_pairing(session_id);
                    if out.ok {
                        self.node.cancel_device_pairing();
                        self.onboarding.pair_modal_open = false;
                        self.onboarding.pair_uri_input.clear();
                        self.onboarding.pair_error = None;
                        self.onboarding.sync_pair_stage(PairDeviceStage::Idle);
                        self.delegation_info = self.node.device_delegation_info();
                        self.status_note = Some("Paired new device cleanly".to_string());
                        self.refresh_weaves();
                    } else {
                        self.onboarding.pair_error = out.error_message;
                    }
                }
                OnboardingAction::IdBadge(action) => {
                    return self.handle_id_badge_action(action);
                }
            },

            Message::IdBadge(action) => {
                return self.handle_id_badge_action(action);
            }

            Message::IdBadgeLongPressFired(seq) => {
                if let Some((active_seq, _)) = self.active_id_press {
                    if active_seq == seq {
                        if let Some((_, item)) = self.active_id_press.take() {
                            self.peek_id = Some(item);
                        }
                    }
                }
            }

            Message::CopyPeekId => {
                if let Some(ref peek) = self.peek_id {
                    let label = peek.label.clone();
                    let raw_id = peek.raw_id.clone();
                    return self.trigger_copy_id(&label, raw_id);
                }
            }

            Message::ClosePeekId => {
                self.peek_id = None;
            }

            Message::OpenIdentityResolution(signer_id) => {
                self.peek_id = None;
                self.identity_resolution_modal = Some(
                    self.node
                        .explain_identity_resolution(signer_id, self.active_weave_id.clone()),
                );
            }

            Message::CloseIdentityResolution => {
                self.identity_resolution_modal = None;
            }

            Message::OpenIdentityProfile(addr) => {
                self.open_identity_profile_modal(addr);
            }

            Message::CloseIdentityProfile => {
                self.identity_overlay_modal = None;
            }

            Message::IdentityOverlayNameChanged(val) => {
                if let Some(ref mut st) = self.identity_overlay_modal {
                    st.display_name = val;
                    st.error = None;
                }
            }

            Message::IdentityOverlayBioChanged(val) => {
                if let Some(ref mut st) = self.identity_overlay_modal {
                    st.bio = val;
                    st.error = None;
                }
            }

            Message::IdentityOverlayFieldChanged(idx, val) => {
                if let Some(ref mut st) = self.identity_overlay_modal {
                    if let Some(f) = st.fields.get_mut(idx) {
                        f.value = val;
                    }
                    st.error = None;
                }
            }

            Message::IdentityOverlayAddField(kind) => {
                if let Some(ref mut st) = self.identity_overlay_modal {
                    let count = st.fields.iter().filter(|f| f.kind == kind).count();
                    let base = match kind {
                        ProfileFieldKind::Phone => "Phone",
                        ProfileFieldKind::Email => "Email",
                        ProfileFieldKind::Organization => "Organization",
                        ProfileFieldKind::Address => "Address",
                    };
                    let label = if count == 0 {
                        base.to_string()
                    } else {
                        format!("{base} {}", count + 1)
                    };
                    st.fields.push(ProfileFieldItem {
                        kind,
                        label,
                        value: String::new(),
                        publish_public: false,
                    });
                }
            }

            Message::IdentityOverlayRemoveField(idx) => {
                if let Some(ref mut st) = self.identity_overlay_modal {
                    if idx < st.fields.len() {
                        st.fields.remove(idx);
                    }
                }
            }

            Message::SaveIdentityOverlay => {
                if let Some(st) = self.identity_overlay_modal.clone() {
                    let out = self.node.set_local_profile_overlay(
                        st.profile.address.clone(),
                        subverse_core::LocalProfileOverlayPatch {
                            display_name: st.display_name,
                            bio: st.bio,
                            fields: st.fields,
                        },
                    );
                    if out.ok {
                        self.identity_overlay_modal = None;
                        self.status_note = Some("Saved local profile overlay".to_string());
                        self.refresh_weaves();
                    } else if let Some(ref mut cur) = self.identity_overlay_modal {
                        cur.error = out.error_message;
                    }
                }
            }

            Message::ClearIdentityOverlay => {
                if let Some(st) = self.identity_overlay_modal.clone() {
                    let out = self.node.set_local_profile_overlay(
                        st.profile.address.clone(),
                        subverse_core::LocalProfileOverlayPatch {
                            display_name: String::new(),
                            bio: String::new(),
                            fields: Vec::new(),
                        },
                    );
                    if out.ok {
                        self.identity_overlay_modal = None;
                        self.status_note = Some("Cleared local profile overlay".to_string());
                        self.refresh_weaves();
                    } else if let Some(ref mut cur) = self.identity_overlay_modal {
                        cur.error = out.error_message;
                    }
                }
            }

            Message::ClearCopyToast(seq) => {
                if let Some((active_seq, _)) = self.copy_toast {
                    if active_seq == seq {
                        self.copy_toast = None;
                    }
                }
            }

            Message::CopyText(label, content) => {
                return self.trigger_copy_id(&label, content);
            }

            Message::NoOp => {}

            Message::PaneResized(pane_grid::ResizeEvent { split, ratio }) => {
                self.panes.resize(split, ratio);
            }

            Message::PaneDragged(pane_grid::DragEvent::Dropped { pane, target }) => {
                self.panes.drop(pane, target);
            }

            Message::PaneDragged(_) => {}

            Message::WeaveFeedScrolled(viewport) => {
                let bounds = viewport.bounds();
                let content = viewport.content_bounds();
                let offset = viewport.absolute_offset();
                let remaining = (content.height - bounds.height - offset.y).max(0.0);
                let near_bottom = content.height <= bounds.height + 4.0 || remaining <= 72.0;
                if near_bottom {
                    self.weave_feed_at_bottom = true;
                    self.weave_feed_unread_below = 0;
                } else if !self
                    .weave_feed_force_follow_until
                    .is_some_and(|t| std::time::Instant::now() <= t)
                {
                    self.weave_feed_at_bottom = false;
                }
            }

            Message::JumpWeaveFeedToBottom => {
                self.weave_feed_at_bottom = true;
                self.weave_feed_unread_below = 0;
                self.pending_weave_scroll_bottom = true;
            }

            Message::LocationPermissionRequested(reply_tx) => {
                if let Some(prev) = self.location_permission_prompt.replace(reply_tx) {
                    let _ = prev.send(DesktopLocationDecision::Deny);
                }
            }

            Message::AnswerLocationPermission(decision) => {
                if let Some(tx) = self.location_permission_prompt.take() {
                    let _ = tx.send(decision);
                }
            }

            Message::OpenLocationShareModal { send_to_weave } => {
                self.active_location_shares = self.node.active_location_shares();
                self.location_share_modal = Some(LocationShareModalState {
                    send_to_weave,
                    custom_minutes: "30".to_string(),
                    busy: false,
                    error: None,
                });
            }

            Message::CloseLocationShareModal => {
                self.location_share_modal = None;
            }

            Message::LocationCustomMinutesChanged(val) => {
                if let Some(ref mut m) = self.location_share_modal {
                    m.custom_minutes = val;
                    m.error = None;
                }
            }

            Message::StartCustomLocationShare => {
                if let Some(ref mut m) = self.location_share_modal {
                    match m.custom_minutes.trim().parse::<f64>() {
                        Ok(mins) if mins.is_finite() && mins > 0.0 && mins <= 10_080.0 => {
                            let duration_ms = (mins * 60_000.0).round() as u64;
                            return self.update(Message::StartLocationShare { duration_ms });
                        }
                        _ => {
                            m.error = Some("Enter a valid number of minutes (e.g. 30).".to_string());
                        }
                    }
                }
            }

            Message::StartLocationShare { duration_ms } => {
                let send_to_weave = self
                    .location_share_modal
                    .as_ref()
                    .and_then(|m| m.send_to_weave.clone());
                if let Some(ref mut m) = self.location_share_modal {
                    if m.busy {
                        return Task::none();
                    }
                    m.busy = true;
                    m.error = None;
                }
                let node = Arc::clone(&self.node);
                let target_clone = send_to_weave.clone();
                return Task::perform(
                    async move {
                        tokio::task::spawn_blocking(move || {
                            node.share_location(duration_ms, target_clone)
                        })
                        .await
                        .unwrap_or_else(|e| EvalOutcome {
                            ok: false,
                            error_message: Some(format!("Location share task failed: {e}")),
                            stack_depth: 0,
                        })
                    },
                    move |outcome| Message::LocationShareFinished {
                        duration_ms,
                        send_to_weave: send_to_weave.clone(),
                        outcome,
                    },
                );
            }

            Message::LocationShareFinished {
                duration_ms,
                send_to_weave,
                outcome,
            } => {
                self.active_location_shares = self.node.active_location_shares();
                self.refresh_stack_and_suggestions();
                if outcome.ok {
                    self.location_share_modal = None;
                    let kind_lbl = if duration_ms == 0 {
                        "Location snapshot".to_string()
                    } else if duration_ms % 3_600_000 == 0 {
                        format!("Live Location ({}h)", duration_ms / 3_600_000)
                    } else {
                        format!("Live Location ({}m)", (duration_ms / 60_000).max(1))
                    };
                    if let Some(ref wid) = send_to_weave {
                        self.mark_weave_user_submit();
                        self.refresh_active_weave_scope(wid);
                        self.status_note = Some(format!("Shared {kind_lbl} in conversation"));
                    } else {
                        self.status_note = Some(format!("Pushed {kind_lbl} stream onto Stack (ToS)"));
                    }
                } else if let Some(ref mut m) = self.location_share_modal {
                    m.busy = false;
                    m.error = outcome
                        .error_message
                        .or_else(|| Some("Could not read system location.".to_string()));
                } else {
                    self.last_error = outcome.error_message;
                }
            }

            Message::StopLocationShare(stream_id_opt) => {
                let out = self.node.stop_location_share(stream_id_opt);
                self.active_location_shares = self.node.active_location_shares();
                self.refresh_stack_and_suggestions();
                if let Some(wid) = self.active_weave_id.clone() {
                    self.refresh_active_weave_scope(&wid);
                }
                if out.ok {
                    self.status_note = Some("Stopped live location sharing".to_string());
                } else {
                    self.last_error = out.error_message;
                }
            }
        }

        if self.pending_weave_scroll_bottom {
            self.pending_weave_scroll_bottom = false;
            return scrollable::snap_to(
                DocScope::WeaveFeed.scrollable_id(),
                scrollable::RelativeOffset::END,
            );
        }

        Task::none()
    }

    pub(crate) fn trigger_copy_id(&mut self, label: &str, raw_id: String) -> Task<Message> {
        let msg = format!("✓ Copied {label}");
        self.copy_toast_seq = self.copy_toast_seq.wrapping_add(1);
        let toast_seq = self.copy_toast_seq;
        self.copy_toast = Some((toast_seq, msg.clone()));
        self.status_note = Some(msg);
        Task::batch([
            iced::clipboard::write(raw_id),
            Task::perform(
                async move {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    toast_seq
                },
                Message::ClearCopyToast,
            ),
        ])
    }

    pub(crate) fn handle_id_badge_action(&mut self, action: visual_hash::IdBadgeAction) -> Task<Message> {
        match action {
            visual_hash::IdBadgeAction::PressStart {
                label,
                raw_id,
                show_portrait,
            } => {
                self.id_press_seq = self.id_press_seq.wrapping_add(1);
                let seq = self.id_press_seq;
                self.active_id_press = Some((
                    seq,
                    PeekIdState {
                        label,
                        raw_id,
                        show_portrait,
                    },
                ));
                Task::perform(
                    async move {
                        tokio::time::sleep(std::time::Duration::from_millis(450)).await;
                        seq
                    },
                    Message::IdBadgeLongPressFired,
                )
            }
            visual_hash::IdBadgeAction::PressRelease => {
                if let Some((_, item)) = self.active_id_press.take() {
                    return self.trigger_copy_id(&item.label, item.raw_id);
                }
                Task::none()
            }
            visual_hash::IdBadgeAction::PressCancel => {
                self.active_id_press = None;
                Task::none()
            }
            visual_hash::IdBadgeAction::RightClick {
                label,
                raw_id,
                show_portrait,
            } => {
                self.active_id_press = None;
                self.peek_id = Some(PeekIdState {
                    label,
                    raw_id,
                    show_portrait,
                });
                Task::none()
            }
        }
    }

    pub(crate) fn view_peek_id_modal<'a>(&'a self, peek: &'a PeekIdState) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);
        let mut col = column![
            row![
                text(peek.label.as_str()).size(15).color(p.text_primary),
                horizontal_space(),
                button(text("✕ Close").size(12))
                    .padding([4, 9])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::ClosePeekId),
            ]
            .align_y(Alignment::Center),
            horizontal_rule(1),
        ]
        .spacing(10);

        if peek.show_portrait {
            col = col.push(
                container(visual_hash::visual_hash_avatar(&peek.raw_id, 72.0))
                    .width(Length::Fill)
                    .center_x(Length::Fill),
            );
        }

        col = col.push(
            text_input("", &peek.raw_id)
                .font(Font::MONOSPACE)
                .size(12)
                .on_input(|_| Message::NoOp),
        );
        col = col.push(
            row![
                text("Select text above to copy, or use the button")
                    .size(11)
                    .color(p.text_muted),
                horizontal_space(),
                button(text("👤 Profile / Overlay").size(12))
                    .padding([6, 10])
                    .style(subtle_button(dark, false, 7.0))
                    .on_press(Message::OpenIdentityProfile(peek.raw_id.clone())),
                button(text("🔗 Identity Resolution").size(12))
                    .padding([6, 10])
                    .style(subtle_button(dark, false, 7.0))
                    .on_press(Message::OpenIdentityResolution(peek.raw_id.clone())),
                button(text("📋 Copy Full ID").size(12))
                    .padding([6, 12])
                    .style(primary_button(dark, 7.0))
                    .on_press(Message::CopyPeekId),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );

        container(col)
            .padding(18)
            .max_width(480.0)
            .width(Length::Fill)
            .style(card_box(dark, true, 12.0))
            .into()
    }

    pub(crate) fn view_identity_resolution_modal<'a>(
        &'a self,
        res: &'a subverse_core::IdentityResolutionView,
    ) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let mut col = column![
            row![
                text("🔗 Identity Resolution").size(16).color(p.text_primary),
                horizontal_space(),
                button(text("✕ Close").size(12))
                    .padding([4, 9])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::CloseIdentityResolution),
            ]
            .align_y(Alignment::Center),
            horizontal_rule(1),
        ]
        .spacing(12);

        let shown_title = if res.is_own {
            format!("{} (You)", res.canonical_name)
        } else {
            res.canonical_name.clone()
        };
        let canonical_card = container(
            column![
                text("DISPLAYED AS (CANONICAL IDENTITY)")
                    .size(10)
                    .color(p.text_muted),
                row![
                    visual_hash::visual_hash_avatar(&res.canonical_address, 42.0),
                    column![
                        selectable_text(shown_title).size(14).color(p.text_primary),
                        selectable_text(format!("Why selected: {}", res.selection_reason))
                            .size(11)
                            .color(p.accent),
                        selectable_text(res.canonical_address.as_str())
                            .size(10)
                            .font(Font::MONOSPACE)
                            .color(p.text_muted),
                    ]
                    .spacing(2)
                    .width(Length::Fill),
                    button(text("📋 Copy").size(11))
                        .padding([4, 8])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::CopyText(
                            "Canonical Root ID".to_string(),
                            res.canonical_address.clone(),
                        )),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            ]
            .spacing(6),
        )
        .padding(10)
        .width(Length::Fill)
        .style(card_box(dark, false, 8.0));
        col = col.push(canonical_card);

        if res.signer_address != res.canonical_address {
            let signer_card = container(
                column![
                    text("SIGNED BY STREAM AUTHOR")
                        .size(10)
                        .color(p.text_muted),
                    row![
                        visual_hash::visual_hash_avatar(&res.signer_address, 36.0),
                        column![
                            selectable_text(res.signer_name.as_str())
                                .size(13)
                                .color(p.text_primary),
                            selectable_text(res.signer_address.as_str())
                                .size(10)
                                .font(Font::MONOSPACE)
                                .color(p.text_muted),
                        ]
                        .spacing(2)
                        .width(Length::Fill),
                        button(text("📋 Copy").size(11))
                            .padding([4, 8])
                            .style(subtle_button(dark, false, 6.0))
                            .on_press(Message::CopyText(
                                "Signer Root ID".to_string(),
                                res.signer_address.clone(),
                            )),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                ]
                .spacing(6),
            )
            .padding(10)
            .width(Length::Fill)
            .style(card_box(dark, false, 8.0));
            col = col.push(signer_card);
        }

        if res.members.len() > 1 {
            let mut members_col = column![
                text(format!("MERGED EQUIVALENCE GROUP ({})", res.members.len()))
                    .size(10)
                    .color(p.text_muted)
            ]
            .spacing(6);
            for m in &res.members {
                let mut tags = vec![m.role.clone()];
                if m.is_signer {
                    tags.push("message signer".to_string());
                }
                if m.is_local_persona {
                    tags.push("local key".to_string());
                }
                members_col = members_col.push(
                    row![
                        visual_hash::visual_hash_avatar(&m.address, 22.0),
                        selectable_text(m.display_name.as_str())
                            .size(12)
                            .color(p.text_primary),
                        selectable_text(format!("({})", tags.join(" · ")))
                            .size(11)
                            .color(p.text_muted),
                        horizontal_space(),
                        selectable_text(&m.address[..m.address.len().min(12)])
                            .size(10)
                            .font(Font::MONOSPACE)
                            .color(p.text_muted),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            }
            col = col.push(
                container(members_col)
                    .padding(10)
                    .width(Length::Fill)
                    .style(card_box(dark, false, 8.0)),
            );
        }

        if !res.proofs.is_empty() {
            let mut proofs_col = column![
                text(format!("VERIFIED MUTUAL ASSERTIONS ({})", res.proofs.len()))
                    .size(10)
                    .color(p.text_muted)
            ]
            .spacing(6);
            for pr in &res.proofs {
                let lbl_sfx = pr
                    .label
                    .as_deref()
                    .map(|l| format!(" · \"{l}\""))
                    .unwrap_or_default();
                proofs_col = proofs_col.push(
                    column![
                        selectable_text(format!("✓ {} ──same_actor_as──▶ {}", pr.from_name, pr.to_name))
                            .size(12)
                            .color(p.text_primary),
                        selectable_text(format!(
                            "role: {}{} · scope: {} · {}",
                            pr.role, lbl_sfx, pr.scope, pr.verified_at_display
                        ))
                        .size(10)
                        .color(p.text_muted),
                    ]
                    .spacing(1),
                );
            }
            col = col.push(
                container(scrollable(proofs_col).height(Length::Shrink))
                    .max_height(190.0)
                    .padding(10)
                    .width(Length::Fill)
                    .style(card_box(dark, false, 8.0)),
            );
        }

        container(col)
            .padding(18)
            .max_width(560.0)
            .width(Length::Fill)
            .style(card_box(dark, true, 12.0))
            .into()
    }

    pub(crate) fn open_identity_profile_modal(&mut self, addr: String) {
        self.peek_id = None;
        let prof = self.node.identity_profile(addr);
        // Build unified woven field rows: start with any public fields + standard 4 kinds,
        // filling `value` only where our contact stream asserts an override.
        let mut fields: Vec<ProfileFieldItem> = prof.overlay_fields.clone();
        for pf in &prof.public_fields {
            let covered = fields.iter().any(|of| {
                of.kind == pf.kind && of.label.trim().eq_ignore_ascii_case(pf.label.trim())
            });
            if !covered {
                fields.push(ProfileFieldItem {
                    kind: pf.kind,
                    label: pf.label.clone(),
                    value: String::new(),
                    publish_public: false,
                });
            }
        }
        for (kind, default_lbl) in [
            (ProfileFieldKind::Phone, "Phone"),
            (ProfileFieldKind::Email, "Email"),
            (ProfileFieldKind::Organization, "Organization"),
            (ProfileFieldKind::Address, "Address"),
        ] {
            if !fields.iter().any(|f| f.kind == kind) {
                fields.push(ProfileFieldItem {
                    kind,
                    label: default_lbl.to_string(),
                    value: String::new(),
                    publish_public: false,
                });
            }
        }
        self.identity_overlay_modal = Some(IdentityOverlayModalState {
            display_name: prof.overlay_display_name.clone(),
            bio: prof.overlay_bio.clone(),
            fields,
            profile: prof,
            error: None,
        });
    }

    pub(crate) fn view_identity_overlay_modal<'a>(
        &'a self,
        st: &'a IdentityOverlayModalState,
    ) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);
        let prof = &st.profile;

        let pub_name_placeholder = if prof.public_display_name.trim().is_empty() {
            "Public: No public name (type to set local name)".to_string()
        } else {
            format!("Public: {} (type to override locally)", prof.public_display_name)
        };
        let pub_bio_placeholder = if prof.public_bio.trim().is_empty() {
            "Public bio: none (type to add local note)".to_string()
        } else {
            format!("Public: {}", prof.public_bio)
        };

        let mut col = column![
            row![
                visual_hash::visual_hash_badge(
                    &prof.address,
                    &format!("{} Root ID", prof.effective_display_name),
                    34.0,
                    dark,
                    Message::IdBadge,
                ),
                column![
                    selectable_text(prof.effective_display_name.as_str())
                        .size(16)
                        .color(p.text_primary),
                    text("Merged profile (your contact assertions override their public fields)")
                        .size(11)
                        .color(p.text_muted),
                ]
                .spacing(1),
                horizontal_space(),
                button(text("✕ Close").size(12))
                    .padding([4, 9])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::CloseIdentityProfile),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            horizontal_rule(1),
        ]
        .spacing(10);

        let name_badge = if !st.display_name.trim().is_empty() {
            "Yours"
        } else {
            "Public"
        };
        let bio_badge = if !st.bio.trim().is_empty() {
            "Yours"
        } else {
            "Public"
        };

        let mut ov_col = column![
            row![
                container(
                    text("Name")
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                )
                .width(Length::Fixed(92.0)),
                text_input(&pub_name_placeholder, &st.display_name)
                    .size(13)
                    .on_input(Message::IdentityOverlayNameChanged)
                    .width(Length::Fill),
                container(text(name_badge).size(10).color(if name_badge == "Yours" {
                    p.accent
                } else {
                    p.text_muted
                }))
                .padding([2, 6])
                .style(chip_box(dark, 5.0)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
            row![
                container(
                    text("Bio / Note")
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                )
                .width(Length::Fixed(92.0)),
                text_input(&pub_bio_placeholder, &st.bio)
                    .size(13)
                    .on_input(Message::IdentityOverlayBioChanged)
                    .width(Length::Fill),
                container(text(bio_badge).size(10).color(if bio_badge == "Yours" {
                    p.accent
                } else {
                    p.text_muted
                }))
                .padding([2, 6])
                .style(chip_box(dark, 5.0)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        ]
        .spacing(7);

        if !prof.public_bio.trim().is_empty() && st.bio.trim().is_empty() {
            ov_col = ov_col.push(
                container(
                    selectable_text(prof.public_bio.as_str())
                        .size(11)
                        .color(p.text_muted),
                )
                .padding([4, 8])
                .width(Length::Fill)
                .style(chip_box(dark, 6.0)),
            );
        }

        for (idx, f) in st.fields.iter().enumerate() {
            let pub_match = prof
                .public_fields
                .iter()
                .find(|pf| {
                    pf.kind == f.kind && pf.label.trim().eq_ignore_ascii_case(f.label.trim())
                })
                .or_else(|| prof.public_fields.iter().find(|pf| pf.kind == f.kind))
                .map(|pf| pf.value.trim())
                .filter(|s| !s.is_empty());
            let placeholder = match pub_match {
                Some(pv) => format!("Public: {pv}"),
                None => format!("{} (optional local assertion)", f.label),
            };
            let src_badge = if !f.value.trim().is_empty() {
                "Yours"
            } else if pub_match.is_some() {
                "Public"
            } else {
                "—"
            };
            ov_col = ov_col.push(
                row![
                    container(
                        text(f.label.as_str())
                            .size(11)
                            .font(Font::MONOSPACE)
                            .color(p.text_muted),
                    )
                    .width(Length::Fixed(92.0)),
                    text_input(&placeholder, &f.value)
                        .size(12)
                        .on_input(move |v| Message::IdentityOverlayFieldChanged(idx, v))
                        .width(Length::Fill),
                    container(text(src_badge).size(10).color(if src_badge == "Yours" {
                        p.accent
                    } else {
                        p.text_muted
                    }))
                    .padding([2, 6])
                    .style(chip_box(dark, 5.0)),
                    button(text("✕").size(11))
                        .padding([3, 7])
                        .style(subtle_button(dark, false, 5.0))
                        .on_press(Message::IdentityOverlayRemoveField(idx)),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            );
        }

        ov_col = ov_col.push(
            row![
                button(text("+ Phone").size(11))
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 5.0))
                    .on_press(Message::IdentityOverlayAddField(ProfileFieldKind::Phone)),
                button(text("+ Email").size(11))
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 5.0))
                    .on_press(Message::IdentityOverlayAddField(ProfileFieldKind::Email)),
                button(text("+ Org").size(11))
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 5.0))
                    .on_press(Message::IdentityOverlayAddField(
                        ProfileFieldKind::Organization
                    )),
                button(text("+ Address").size(11))
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 5.0))
                    .on_press(Message::IdentityOverlayAddField(ProfileFieldKind::Address)),
            ]
            .spacing(6),
        );

        col = col.push(scrollable(ov_col).height(Length::Shrink).width(Length::Fill));

        if let Some(ref err) = st.error {
            col = col.push(selectable_text(err.as_str()).size(12).color(p.danger));
        }

        let mut footer = row![].spacing(8).align_y(Alignment::Center);
        if prof.has_overlay {
            footer = footer.push(
                button(text("Reset Overrides").size(12))
                    .padding([6, 12])
                    .style(subtle_button(dark, false, 7.0))
                    .on_press(Message::ClearIdentityOverlay),
            );
        }
        footer = footer
            .push(horizontal_space())
            .push(
                button(text("Cancel").size(12))
                    .padding([6, 12])
                    .style(subtle_button(dark, false, 7.0))
                    .on_press(Message::CloseIdentityProfile),
            )
            .push(
                button(text("Save").size(12))
                    .padding([6, 14])
                    .style(primary_button(dark, 7.0))
                    .on_press(Message::SaveIdentityOverlay),
            );
        col = col.push(footer);

        container(col)
            .padding(18)
            .max_width(540.0)
            .width(Length::Fill)
            .style(card_box(dark, true, 12.0))
            .into()
    }

    pub(crate) fn find_map_node_in_ui<'a>(
        &'a self,
        target_map_id: &str,
    ) -> Option<(&'a UiTree, &'a subverse_core::UiNode)> {
        let search_tree = |t: &'a UiTree| -> Option<(&'a UiTree, &'a subverse_core::UiNode)> {
            for n in &t.nodes {
                if let UiKind::Map { ref map_id, .. } = n.kind {
                    if map_id == target_map_id {
                        return Some((t, n));
                    }
                }
            }
            None
        };
        if let Some(ref it) = self.inspected_tree {
            if let Some(hit) = search_tree(it) {
                return Some(hit);
            }
        }
        if let Some(ref scope) = self.weave_scope {
            if let Some(ref hdr) = scope.focused_header {
                if let Some(hit) = search_tree(&hdr.content) {
                    return Some(hit);
                }
            }
            if let Some(ref col) = scope.collection_tree {
                if let Some(hit) = search_tree(col) {
                    return Some(hit);
                }
            }
            for wi in &scope.items {
                if let Some(hit) = search_tree(&wi.content) {
                    return Some(hit);
                }
            }
        }
        for wi in &self.weave_items {
            if let Some(hit) = search_tree(&wi.content) {
                return Some(hit);
            }
        }
        None
    }

    pub(crate) fn find_map_defaults_in_ui(
        &self,
        target_map_id: &str,
    ) -> Option<(f64, f64, f64, usize)> {
        let (_, n) = self.find_map_node_in_ui(target_map_id)?;
        if let UiKind::Map {
            initial_center_lat,
            initial_center_lon,
            initial_zoom,
            ref markers,
            ..
        } = n.kind
        {
            Some((
                initial_center_lat,
                initial_center_lon,
                initial_zoom,
                markers.len(),
            ))
        } else {
            None
        }
    }

    pub(crate) fn has_visible_map(&self) -> bool {
        let tree_has_map = |t: &UiTree| {
            t.nodes.iter().any(|n| matches!(n.kind, UiKind::Map { .. }))
        };
        if self.expanded_map_id.is_some() {
            return true;
        }
        if self.inspected_tree.as_ref().is_some_and(tree_has_map) {
            return true;
        }
        if let Some(ref scope) = self.weave_scope {
            if scope
                .focused_header
                .as_ref()
                .is_some_and(|h| tree_has_map(&h.content))
                || scope.collection_tree.as_ref().is_some_and(tree_has_map)
                || scope.items.iter().any(|wi| tree_has_map(&wi.content))
            {
                return true;
            }
        }
        self.weave_items.iter().any(|wi| tree_has_map(&wi.content))
    }

}
