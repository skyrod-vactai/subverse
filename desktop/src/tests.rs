    use super::*;
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};

    static TEST_ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn desktop_boots_inside_tokio_runtime_with_empty_weaves_and_core_schemas() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            assert!(
                app.weaves
                    .iter()
                    .all(|w| w.weave_id.starts_with("peer:")),
                "no mock demo weaves should be seeded"
            );
            assert!(!app.schemas.is_empty());
            assert!(!app.identity.display_name.is_empty());
            assert!(!app.identity.address.is_empty());

            let _ = app.update(Message::RunWord("\"SubverseIdentity\" schema graph-query".to_string()));
            assert_eq!(app.stack.len(), 1);
            assert!(app.inspected_tree.is_some());

            // Also exercise full view tree construction without panic
            let _element = app.view();
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn ingested_and_dropped_images_render_cached_handles_and_open_lightbox() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_img_test_{ns}"));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let png_path = tmp_dir.join("drop_test.png");
        let img = ::image::RgbaImage::from_fn(24, 24, |x, y| {
            ::image::Rgba([(x * 10) as u8, (y * 10) as u8, 180, 255])
        });
        img.save(&png_path).unwrap();

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let _ = app.update(Message::ImageFileDropped(png_path.clone()));
            assert_eq!(app.last_error, None);
            assert_eq!(app.stack.len(), 1);

            let tree = app
                .inspected_tree
                .as_ref()
                .expect("dropped image should inspect on ToS");
            let root = &tree.nodes[tree.root as usize];
            let bytes = match &root.kind {
                subverse_core::UiKind::Image {
                    preview_bytes: Some(ref b),
                    ..
                } => b.clone(),
                other => panic!("expected UiKind::Image with preview_bytes, got {other:?}"),
            };
            assert!(!bytes.is_empty());

            let (h1, dims1) = ui_tree::cached_image_for_bytes(&bytes).expect("cached image 1");
            let (h2, dims2) = ui_tree::cached_image_for_bytes(&bytes).expect("cached image 2");
            assert_eq!(dims1, (24, 24));
            assert_eq!(dims2, (24, 24));
            assert_eq!(h1.id(), h2.id(), "cached image handles must reuse GPU id");

            let _ = app.update(Message::UiTreeAction(UiAction::OpenImage {
                title: "drop_test".to_string(),
                bytes,
            }));
            assert!(app.lightbox.is_some());
            {
                let _modal_view = app.view();
            }

            let _ = app.update(Message::CloseLightbox);
            assert!(app.lightbox.is_none());
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn emoji_buttons_and_spec_glyphs_rasterize_to_non_empty_pixels() {
        use iced::advanced::graphics::text::{cosmic_text, font_system};

        configure_emoji_fonts();

        let colrv1_path =
            std::path::Path::new("/usr/share/fonts/google-noto-color-emoji-fonts/Noto-COLRv1.ttf");
        if colrv1_path.is_file() {
            let colrv1_bytes = std::fs::read(colrv1_path).unwrap();
            assert!(
                theme::is_unrenderable_colrv1_face(&colrv1_bytes, 0),
                "expected system Noto-COLRv1.ttf to be detected as unrenderable COLRv1"
            );
        }

        let mut fs = font_system().write().unwrap();
        let raw = fs.raw();
        for face in raw.db().faces() {
            let id = face.id;
            let unrenderable = raw
                .db()
                .with_face_data(id, theme::is_unrenderable_colrv1_face)
                .unwrap_or(false);
            assert!(
                !unrenderable,
                "unrenderable COLRv1 face should have been pruned from fontdb: {:?}",
                face.families
            );
        }

        const TEST_GLYPHS: &[&str] = &[
            "🔳", "📮", "📤", "▶️", "🔀", "🗑️", "🔍", "🚜", "🛡️", "⚖️", "🎒", "✅", "☯️",
            "👥", "🎤", "🖼️", "📍", "☑", "▶",
        ];
        let glyphs_to_test: Vec<&str> = TEST_GLYPHS.to_vec();

        let mut swash_cache = cosmic_text::SwashCache::new();
        for glyph in &glyphs_to_test {
            let mut buffer =
                cosmic_text::Buffer::new(raw, cosmic_text::Metrics::new(18.0, 22.0));
            buffer.set_size(raw, Some(200.0), Some(40.0));
            buffer.set_text(
                raw,
                glyph,
                cosmic_text::Attrs::new().family(cosmic_text::Family::Name("Noto Color Emoji")),
                cosmic_text::Shaping::Advanced,
            );
            buffer.shape_until_scroll(raw, false);

            let cache_keys: Vec<_> = buffer
                .layout_runs()
                .flat_map(|run| {
                    run.glyphs
                        .iter()
                        .map(|g| g.physical((0.0, 0.0), 1.0).cache_key)
                })
                .collect();

            let rendered_color = cache_keys.into_iter().any(|key| {
                swash_cache
                    .get_image_uncached(raw, key)
                    .is_some_and(|img| {
                        img.content == cosmic_text::SwashContent::Color
                            && img.placement.width > 0
                            && img.placement.height > 0
                            && img.data.iter().any(|&b| b > 0)
                    })
            });

            assert!(
                rendered_color,
                "glyph {glyph:?} failed to rasterize in full RGBA color under EMOJI_FONT"
            );
        }

        for glyph in &glyphs_to_test {
            let mut buffer =
                cosmic_text::Buffer::new(raw, cosmic_text::Metrics::new(14.0, 18.0));
            buffer.set_size(raw, Some(200.0), Some(40.0));
            buffer.set_text(
                raw,
                glyph,
                cosmic_text::Attrs::new().family(cosmic_text::Family::Monospace),
                cosmic_text::Shaping::Advanced,
            );
            buffer.shape_until_scroll(raw, false);

            let cache_keys: Vec<_> = buffer
                .layout_runs()
                .flat_map(|run| {
                    run.glyphs
                        .iter()
                        .map(|g| g.physical((0.0, 0.0), 1.0).cache_key)
                })
                .collect();

            let rendered = cache_keys.into_iter().any(|key| {
                swash_cache
                    .get_image_uncached(raw, key)
                    .is_some_and(|img| {
                        img.placement.width > 0
                            && img.placement.height > 0
                            && img.data.iter().any(|&b| b > 0)
                    })
            });

            assert!(
                rendered,
                "glyph {glyph:?} failed to rasterize non-empty pixels under family Monospace"
            );
        }

        // Chat message & general SansSerif text must render face emojis and BMP kcats emojis
        // in full RGBA color (not hijacked by monochrome DejaVu Sans / FreeSans / Noto Emoji).
        let sans_color_emojis = [
            "😱", "😀", "🔥", "❤️", "☑", "🗑️", "👥", "✅", "🔳", "⚖️", "☯️", "🛡️",
        ];
        for glyph in &sans_color_emojis {
            let mut buffer =
                cosmic_text::Buffer::new(raw, cosmic_text::Metrics::new(16.0, 20.0));
            buffer.set_size(raw, Some(200.0), Some(40.0));
            buffer.set_text(
                raw,
                glyph,
                cosmic_text::Attrs::new().family(cosmic_text::Family::SansSerif),
                cosmic_text::Shaping::Advanced,
            );
            buffer.shape_until_scroll(raw, false);

            let cache_keys: Vec<_> = buffer
                .layout_runs()
                .flat_map(|run| {
                    run.glyphs
                        .iter()
                        .map(|g| g.physical((0.0, 0.0), 1.0).cache_key)
                })
                .collect();

            let rendered_color = cache_keys.into_iter().any(|key| {
                swash_cache
                    .get_image_uncached(raw, key)
                    .is_some_and(|img| {
                        img.content == cosmic_text::SwashContent::Color
                            && img.placement.width > 0
                            && img.placement.height > 0
                            && img.data.iter().any(|&b| b > 0)
                    })
            });

            assert!(
                rendered_color,
                "glyph {glyph:?} failed to rasterize in full RGBA color under Family::SansSerif"
            );
        }

        // Non-emoji UI symbols must still rasterize to non-empty pixels after pruning
        // monochrome emoji-stealing fallback fonts.
        let ui_symbols = ["→", "←", "↳", "✕", "✓", "✎", "●", "⇄", "↻", "×", "☾", "…"];
        for sym in &ui_symbols {
            let mut buffer =
                cosmic_text::Buffer::new(raw, cosmic_text::Metrics::new(14.0, 18.0));
            buffer.set_size(raw, Some(200.0), Some(40.0));
            buffer.set_text(
                raw,
                sym,
                cosmic_text::Attrs::new().family(cosmic_text::Family::SansSerif),
                cosmic_text::Shaping::Advanced,
            );
            buffer.shape_until_scroll(raw, false);

            let cache_keys: Vec<_> = buffer
                .layout_runs()
                .flat_map(|run| {
                    run.glyphs
                        .iter()
                        .map(|g| g.physical((0.0, 0.0), 1.0).cache_key)
                })
                .collect();

            let rendered = cache_keys.into_iter().any(|key| {
                swash_cache
                    .get_image_uncached(raw, key)
                    .is_some_and(|img| {
                        img.placement.width > 0
                            && img.placement.height > 0
                            && img.data.iter().any(|&b| b > 0)
                    })
            });

            assert!(
                rendered,
                "UI symbol {sym:?} failed to rasterize under Family::SansSerif"
            );
        }

        let resolve_family_name = |raw_fs: &mut cosmic_text::FontSystem, attrs: cosmic_text::Attrs<'_>| -> String {
            let mut buf =
                cosmic_text::Buffer::new(raw_fs, cosmic_text::Metrics::new(14.0, 18.0));
            buf.set_size(raw_fs, Some(400.0), Some(60.0));
            buf.set_text(
                raw_fs,
                "Frequent bouts of forgetfulness",
                attrs,
                cosmic_text::Shaping::Advanced,
            );
            buf.shape_until_scroll(raw_fs, false);
            let font_id = buf
                .layout_runs()
                .flat_map(|r| r.glyphs.iter())
                .map(|g| g.font_id)
                .next()
                .expect("shaped glyphs");
            raw_fs
                .db()
                .face(font_id)
                .and_then(|f| f.families.first())
                .map(|(n, _)| n.clone())
                .unwrap_or_default()
        };

        let sans_reg = resolve_family_name(
            raw,
            cosmic_text::Attrs::new().family(cosmic_text::Family::SansSerif),
        );
        let sans_bold = resolve_family_name(
            raw,
            cosmic_text::Attrs::new()
                .family(cosmic_text::Family::SansSerif)
                .weight(cosmic_text::Weight::BOLD),
        );
        let sans_ital = resolve_family_name(
            raw,
            cosmic_text::Attrs::new()
                .family(cosmic_text::Family::SansSerif)
                .style(cosmic_text::Style::Italic),
        );
        let sans_bold_ital = resolve_family_name(
            raw,
            cosmic_text::Attrs::new()
                .family(cosmic_text::Family::SansSerif)
                .weight(cosmic_text::Weight::BOLD)
                .style(cosmic_text::Style::Italic),
        );
        assert_eq!(
            sans_reg, sans_bold,
            "SansSerif Bold drifted to fallback {sans_bold}"
        );
        assert_eq!(
            sans_reg, sans_ital,
            "SansSerif Italic drifted to fallback {sans_ital}"
        );
        assert_eq!(
            sans_reg, sans_bold_ital,
            "SansSerif Bold+Italic drifted to fallback {sans_bold_ital}"
        );
        for bad in ["Comfortaa", "Source Code Pro", "DejaVu Sans", "FreeSans"] {
            assert_ne!(sans_reg, bad, "SansSerif must not resolve to {bad}");
        }

        let mono_reg = resolve_family_name(
            raw,
            cosmic_text::Attrs::new().family(cosmic_text::Family::Monospace),
        );
        let mono_bold = resolve_family_name(
            raw,
            cosmic_text::Attrs::new()
                .family(cosmic_text::Family::Monospace)
                .weight(cosmic_text::Weight::BOLD),
        );
        assert_eq!(
            mono_reg, mono_bold,
            "Monospace Bold drifted to fallback {mono_bold}"
        );
    }

    #[test]
    fn kcats_emoji_highlighter_isolates_bmp_and_color_emojis() {
        let sample = "[[☑] [🗑️ 👥 [inputs] 🔍 [📤] 🚜 ▶ [display] 🔍 🔀 [📮]";
        let ranges = theme::find_emoji_ranges(sample);
        let slices: Vec<&str> = ranges.iter().map(|r| &sample[r.clone()]).collect();
        assert_eq!(
            slices,
            vec!["☑", "🗑️", "👥", "🔍", "📤", "🚜", "▶", "🔍", "🔀", "📮"]
        );
    }

    #[test]
    fn stack_drag_state_activates_after_threshold_and_clears_on_release() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_drag_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let _ = app.update(Message::RunWord("\"hello\" ".to_string()));
            assert_eq!(app.stack.len(), 1);

            let _ = app.update(Message::StackPillPressed(0));
            assert!(app.stack_drag.as_ref().is_some_and(|d| !d.active));

            let _ = app.update(Message::StackDragMoved(Point::new(100.0, 500.0)));
            assert!(app.stack_drag.as_ref().is_some_and(|d| !d.active));

            let _ = app.update(Message::StackDragMoved(Point::new(100.0, 480.0)));
            assert!(app.stack_drag.as_ref().is_some_and(|d| d.active));

            let _ = app.update(Message::WeaveDropTargetEnter("peer:test".to_string()));
            assert_eq!(app.weave_drop_target.as_deref(), Some("peer:test"));

            // Exercise view() while drag ghost is active
            let _ = app.view();

            let _ = app.update(Message::StackDragReleased);
            assert!(app.stack_drag.is_none());
            assert!(app.weave_drop_target.is_none());
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn stack_drag_onto_stream_pipe_puts_item_and_preserves_inspector_on_press() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_stream_drag_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let _ = app.update(Message::RunWord(
                r#""My Blog" stream 👥 weave"#.to_string(),
            ));
            assert!(app.last_error.is_none(), "setup error: {:?}", app.last_error);
            let _ = app.update(Message::RunWord(r#"🗑️ "Hello Blog""#.to_string()));
            assert!(app.last_error.is_none(), "post push error: {:?}", app.last_error);
            assert_eq!(app.stack.len(), 2);
            assert_eq!(app.stack[0].type_name, "Text");
            assert_eq!(app.stack[1].type_name, "Stream");
            assert!(app.stack[1].is_container);

            // Click slot #1 (the Stream) -> selects slot 1 in inspector
            let _ = app.update(Message::StackPillPressed(1));
            let _ = app.update(Message::StackDragReleased);
            assert_eq!(app.selected_slot, 1);

            // Begin dragging slot #0: pressing slot #0 must NOT clobber the inspected Stream at #1!
            let _ = app.update(Message::StackPillPressed(0));
            assert_eq!(app.selected_slot, 1);
            let _ = app.update(Message::StackDragMoved(Point::new(50.0, 500.0)));
            let _ = app.update(Message::StackDragMoved(Point::new(150.0, 500.0)));
            assert!(app.stack_drag.as_ref().is_some_and(|d| d.active));

            // Hover and render while targeting slot #1
            let _ = app.update(Message::StackSlotDropTargetEnter(1));
            assert_eq!(app.stack_slot_drop_target, Some(1));
            let _ = app.view();

            // Release drops "Hello Blog" into the Stream pipe via `put_into`
            let _ = app.update(Message::StackDragReleased);
            assert!(app.last_error.is_none(), "drop error: {:?}", app.last_error);
            assert_eq!(app.stack.len(), 1);
            assert_eq!(app.stack[0].type_name, "Stream");
            assert!(app
                .status_note
                .as_deref()
                .unwrap_or("")
                .contains("My Blog"));

            let blog_weave_id = app
                .weaves
                .iter()
                .find(|w| w.title == "My Blog")
                .map(|w| w.weave_id.clone())
                .expect("view-stream weave registered");
            let mut delivered = false;
            for _ in 0..30 {
                if !app.node.weave_items(blog_weave_id.clone()).is_empty() {
                    delivered = true;
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            }
            assert!(delivered, "expected dropped post to stream into My Blog weave");

            // Dragging a non-stream local pipe onto the Stream pipe rejects cleanly and keeps stack intact
            let _ = app.update(Message::RunWord("timestamps".to_string()));
            assert_eq!(app.stack.len(), 2);
            let _ = app.update(Message::StackPillPressed(0));
            let _ = app.update(Message::StackDragMoved(Point::new(50.0, 500.0)));
            let _ = app.update(Message::StackDragMoved(Point::new(150.0, 500.0)));
            let _ = app.update(Message::StackSlotDropTargetEnter(1));
            let _ = app.view();
            let _ = app.update(Message::StackDragReleased);
            assert!(app.last_error.is_some());
            assert_eq!(app.stack.len(), 2);
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn stack_drag_onto_generic_receptacles_and_kcats_error_recovery() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_receptacle_drag_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            // 1. Drag \o (#0) onto "fo" (#1) -> "foo"
            let _ = app.update(Message::RunWord(r#""fo" \o"#.to_string()));
            assert!(app.last_error.is_none());
            assert_eq!(app.stack.len(), 2);
            assert!(app.stack[1].is_container);
            let _ = app.update(Message::StackPillPressed(0));
            let _ = app.update(Message::StackDragMoved(Point::new(50.0, 500.0)));
            let _ = app.update(Message::StackDragMoved(Point::new(150.0, 500.0)));
            let _ = app.update(Message::StackSlotDropTargetEnter(1));
            let _ = app.view();
            let _ = app.update(Message::StackDragReleased);
            assert!(app.last_error.is_none(), "drop Char->String error: {:?}", app.last_error);
            assert_eq!(app.stack.len(), 1);
            assert_eq!(app.stack[0].summary, "\"foo\"");

            // 2. Drag 42 (#0) onto [[a 1]] association (#1) -> kcats raises error, stack preserved intact
            let _ = app.update(Message::RunWord("🗑️ [[a 1]] association 42".to_string()));
            assert!(app.last_error.is_none());
            assert_eq!(app.stack.len(), 2);
            assert!(app.stack[1].is_container);
            let _ = app.update(Message::StackPillPressed(0));
            let _ = app.update(Message::StackDragMoved(Point::new(50.0, 500.0)));
            let _ = app.update(Message::StackDragMoved(Point::new(150.0, 500.0)));
            let _ = app.update(Message::StackSlotDropTargetEnter(1));
            let _ = app.view();
            let _ = app.update(Message::StackDragReleased);
            assert!(app.last_error.is_some(), "expected kcats error when putting Int into Assoc");
            assert_eq!(app.stack.len(), 2);
            assert_eq!(app.stack[0].summary, "42");
            assert_eq!(app.stack[1].summary, "1 fields");
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn onboarding_overlays_and_qr_introduce_modal_render_cleanly() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_onb_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            assert_eq!(app.sidebar_tab, SidebarTab::Weaves);

            // Exercise QR Introduce modal + QR RGBA rasterization
            let _ = app.update(Message::OpenIntroduceModal);
            assert!(app.onboarding.qr_modal_open);
            assert!(app.onboarding.qr_image.is_some());
            let _ = app.view();
            let _ = app.update(Message::Onboarding(OnboardingAction::CloseQrModal));
            assert!(!app.onboarding.qr_modal_open);

            // Exercise Getting Started overlays across stages
            app.onboarding.status.stage = OnboardingStage::Unprovisioned;
            let _ = app.view();
            let _ = app.update(Message::Onboarding(OnboardingAction::ChooseCreateNew));
            let _ = app.view();
            let _ = app.update(Message::Onboarding(OnboardingAction::ChooseRestore));
            let _ = app.update(Message::Onboarding(OnboardingAction::RestorePhraseChanged(
                "ab".to_string(),
            )));
            assert!(!app.onboarding.restore_suggestions.is_empty());
            let _ = app.view();

            // Exercise 2-step backup flow: view 12 words -> hidden quiz -> caught failure -> back -> accept risk
            app.onboarding.status.stage = OnboardingStage::AwaitingBackup {
                words: vec![
                    "abandon", "ability", "able", "about", "above", "absent", "absorb", "abstract",
                    "absurd", "abuse", "access", "accident",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
                quiz_index_a: 0,
                quiz_index_b: 5,
            };
            assert!(!app.onboarding.backup_quiz_step);
            let _ = app.view();

            let _ = app.update(Message::Onboarding(OnboardingAction::ProceedToBackupQuiz));
            assert!(app.onboarding.backup_quiz_step);
            assert!(!app.onboarding.backup_quiz_failed);
            let _ = app.view();

            let _ = app.update(Message::Onboarding(OnboardingAction::QuizWordAChanged(
                "wrong".to_string(),
            )));
            let _ = app.update(Message::Onboarding(OnboardingAction::ConfirmBackup));
            assert!(app.onboarding.backup_quiz_failed);
            let _ = app.view();

            let _ = app.update(Message::Onboarding(OnboardingAction::BackToBackupWords));
            assert!(!app.onboarding.backup_quiz_step);
            assert!(!app.onboarding.backup_quiz_failed);
            assert!(!app.onboarding.accept_lost_key_risk);
            let _ = app.view();

            let _ = app.update(Message::Onboarding(OnboardingAction::ProceedToBackupQuiz));
            let _ = app.update(Message::Onboarding(OnboardingAction::RevealBackupRiskEscape));
            assert!(app.onboarding.backup_quiz_failed);
            let _ = app.update(Message::Onboarding(
                OnboardingAction::AcceptLostKeyRiskToggled(true),
            ));
            assert!(app.onboarding.accept_lost_key_risk);
            let _ = app.view();

            // Exercise Device Pairing onboarding view + Link New Device modal + Upgrade Delegation modal
            app.onboarding.status.stage = OnboardingStage::Unprovisioned;
            let _ = app.update(Message::Onboarding(OnboardingAction::ChoosePairDevice));
            let _ = app.view();
            let _ = app.update(Message::Onboarding(OnboardingAction::BackToLanding));

            app.onboarding.status.stage = OnboardingStage::Ready;
            let _ = app.update(Message::Onboarding(OnboardingAction::OpenLinkDeviceModal));
            assert!(app.onboarding.pair_modal_open);
            let _ = app.view();
            let _ = app.update(Message::Onboarding(OnboardingAction::CloseLinkDeviceModal));
            assert!(!app.onboarding.pair_modal_open);
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn utf8_draft_slice_balanced_brackets_and_insert_word() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_ide_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        assert_eq!(clamp_char_boundary("🔍+", 0), 0);
        assert_eq!(clamp_char_boundary("🔍+", 1), 0);
        assert_eq!(clamp_char_boundary("🔍+", 4), 4);
        assert_eq!(clamp_char_boundary("🔍+", 99), 5);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            // `InsertWord` inserts canonical word with trailing space and NEVER auto-evaluates
            let _ = app.update(Message::InsertWord("dictionary".to_string()));
            assert_eq!(app.editor.text().trim_end_matches('\n'), "dictionary ");
            assert!(app.stack.is_empty(), "InsertWord must not evaluate onto stack");

            let _ = app.update(Message::InsertWord("🔍".to_string()));
            assert_eq!(app.editor.text().trim_end_matches('\n'), "dictionary 🔍 ");
            assert!(app.stack.is_empty());

            // `draft_before_cursor` handles multi-byte emoji safely
            assert_eq!(draft_before_cursor(&app.editor), "dictionary 🔍 ");

            // `ChipWordClicked` inserts into draft when editor has text, and executes immediately when empty
            let _ = app.update(Message::ClearEditor);
            let _ = app.update(Message::ChipWordClicked("photos".to_string()));
            assert!(
                app.editor.text().trim().is_empty(),
                "ChipWordClicked with empty editor should execute instead of inserting into draft"
            );
            assert_eq!(
                app.stack.len(),
                2,
                "ChipWordClicked(\"photos\") on empty editor must push constraints + returns onto stack"
            );
            let _ = app.update(Message::RunWord("🗑️ 🗑️".to_string()));
            let _ = app.update(Message::LoadEditorText("1 ".to_string()));
            app.editor.perform(text_editor::Action::Move(
                text_editor::Motion::DocumentEnd,
            ));
            let _ = app.update(Message::ChipWordClicked("inc".to_string()));
            assert_eq!(app.editor.text().trim_end_matches('\n'), "1 inc ");
            assert!(app.stack.is_empty());
            let _ = app.update(Message::ClearEditor);

            // Balanced `[` / `]` / `Backspace` outside strings
            let _ = app.update(Message::ClearEditor);
            let _ = app.update(Message::EditorOpenBracket);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "[]");
            assert_eq!(draft_before_cursor(&app.editor), "[");
            assert_eq!(char_after_cursor(&app.editor), Some(']'));

            // Typing `]` over existing closing `]` skips right
            let _ = app.update(Message::EditorCloseBracket);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "[]");
            assert_eq!(draft_before_cursor(&app.editor), "[]");

            // Inside `[]`, Backspace deletes the empty pair together
            let _ = app.update(Message::ClearEditor);
            let _ = app.update(Message::EditorOpenBracket);
            let _ = app.update(Message::EditorBackspace);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "");

            // Immediately after empty `[]`, Backspace deletes the empty pair together
            let _ = app.update(Message::ClearEditor);
            let _ = app.update(Message::EditorOpenBracket);
            let _ = app.update(Message::EditorCloseBracket);
            assert_eq!(draft_before_cursor(&app.editor), "[]");
            let _ = app.update(Message::EditorBackspace);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "");

            // Inside string literal `"..."` or `;;` comment, `[` does NOT auto-pair
            let _ = app.update(Message::LoadEditorText("\"".to_string()));
            app.editor.perform(text_editor::Action::Move(
                text_editor::Motion::DocumentEnd,
            ));
            let _ = app.update(Message::EditorOpenBracket);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "\"[");

            let _ = app.update(Message::LoadEditorText(";; ".to_string()));
            app.editor.perform(text_editor::Action::Move(
                text_editor::Motion::DocumentEnd,
            ));
            let _ = app.update(Message::EditorOpenBracket);
            assert_eq!(app.editor.text().trim_end_matches('\n'), ";; [");
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn desktop_completion_alias_multibyte_replacement_and_repl_history() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_comp_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            // Type `[1 2] map` character-by-character or via Paste and inspect completions
            let _ = app.update(Message::LoadEditorText("[1 2] map".to_string()));
            app.editor.perform(text_editor::Action::Move(
                text_editor::Motion::DocumentEnd,
            ));
            app.refresh_draft_help();
            assert!(
                app.completions
                    .iter()
                    .any(|c| c.word == "🚜" && c.matched_alias.as_deref() == Some("map")),
                "expected `map` completion to surface `🚜` with matched_alias"
            );
            let idx = app
                .completions
                .iter()
                .position(|c| c.word == "🚜")
                .unwrap();
            app.completion_index = Some(idx);
            let _ = app.update(Message::AcceptSelectedCompletion);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "[1 2] 🚜 ");
            assert!(app.completions.is_empty());

            // Multi-byte emoji prefix replacement: `🔍` prefix -> `"🔍"` / `accept_completion_str`
            let _ = app.update(Message::LoadEditorText("1 🔍".to_string()));
            app.editor.perform(text_editor::Action::Move(
                text_editor::Motion::DocumentEnd,
            ));
            let _ = app.update(Message::AcceptCompletion("➕".to_string()));
            assert_eq!(app.editor.text().trim_end_matches('\n'), "1 ➕ ");

            // Expanded module filter & right-click toggle + view render smoke check
            let _ = app.update(Message::ToggleWordsExpanded);
            assert!(app.words_expanded);
            let _ = app.view();
            let _ = app.update(Message::ToggleWordsExpanded);
            assert!(!app.words_expanded);

            // REPL history cycling (`HistoryPrev` / `HistoryNext` + stashed draft restoration)
            let _ = app.update(Message::RunWord("1".to_string()));
            let _ = app.update(Message::RunWord("2 +".to_string()));
            let _ = app.update(Message::LoadEditorText("in-progress".to_string()));
            app.editor.perform(text_editor::Action::Move(
                text_editor::Motion::DocumentEnd,
            ));

            let _ = app.update(Message::HistoryPrev);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "2 +");
            let _ = app.update(Message::HistoryPrev);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "1");
            let _ = app.update(Message::HistoryNext);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "2 +");
            let _ = app.update(Message::HistoryNext);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "in-progress");
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn desktop_completion_tab_cycle_space_accept_and_focus_return() {
        use iced::Size;

        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_tab_cycle_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            app.onboarding.status.stage = OnboardingStage::Ready;

            // 1. Typing 's' produces multiple completions, with NO item actively selected yet.
            let _ = app.update(Message::EditorAction(text_editor::Action::Edit(
                text_editor::Edit::Insert('s'),
            )));
            assert!(
                app.completions.len() >= 2,
                "expected multiple completions for 's', got {}",
                app.completions.len()
            );
            assert_eq!(app.completion_index, None);

            let visible_len = app.completions.len().min(MAX_VISIBLE_COMPLETIONS);
            let second_word = app.completions[1].word.clone();

            // 2. First Tab highlights option 0 (does NOT immediately accept when multiple options exist).
            let _ = app.update(Message::CompletionTab { reverse: false });
            assert_eq!(app.completion_index, Some(0));
            assert_eq!(app.editor.text().trim_end_matches('\n'), "s");

            // 3. Second Tab cycles to option 1.
            let _ = app.update(Message::CompletionTab { reverse: false });
            assert_eq!(app.completion_index, Some(1));

            // 4. Shift+Tab cycles back to option 0, and once more wraps to visible_len - 1.
            let _ = app.update(Message::CompletionTab { reverse: true });
            assert_eq!(app.completion_index, Some(0));
            let _ = app.update(Message::CompletionTab { reverse: true });
            assert_eq!(app.completion_index, Some(visible_len - 1));

            // Wrap forward back to 0, then to 1, and accept with Space (AcceptSelectedCompletion).
            let _ = app.update(Message::CompletionTab { reverse: false });
            assert_eq!(app.completion_index, Some(0));
            let _ = app.update(Message::CompletionTab { reverse: false });
            assert_eq!(app.completion_index, Some(1));
            let _ = app.update(Message::AcceptSelectedCompletion);
            assert_eq!(
                app.editor.text().trim_end_matches('\n'),
                format!("{second_word} ")
            );
            assert!(app.completions.is_empty());
            assert_eq!(app.completion_index, None);

            // 5. Single-option Tab immediately accepts that sole option.
            let _ = app.update(Message::EditorAction(text_editor::Action::Edit(
                text_editor::Edit::Insert('s'),
            )));
            assert!(app.completions.len() >= 2);
            let sole_word = app.completions[0].word.clone();
            app.completions.truncate(1);
            app.completion_index = None;
            let _ = app.update(Message::CompletionTab { reverse: false });
            assert!(app.completions.is_empty());
            assert_eq!(app.completion_index, None);
            assert!(
                app.editor.text().contains(&format!("{sole_word} ")),
                "single-option Tab should accept immediately, got: {:?}",
                app.editor.text()
            );

            // 6. FocusDescendant focuses any Focusable inside workbench_editor_container_id()
            //    and unfocuses focusables outside it (e.g. after clicking a completion chip).
            struct DummyFocusable {
                focused: bool,
            }
            impl operation::Focusable for DummyFocusable {
                fn is_focused(&self) -> bool {
                    self.focused
                }
                fn focus(&mut self) {
                    self.focused = true;
                }
                fn unfocus(&mut self) {
                    self.focused = false;
                }
            }

            let target_id: WidgetId = workbench_editor_container_id().into();
            let other_id: WidgetId = WidgetId::new("other_container");
            let mut outside = DummyFocusable { focused: true };
            let mut inside = DummyFocusable { focused: false };
            let mut focus_op = FocusDescendant::new(target_id.clone());

            let bounds = Rectangle::new(Point::ORIGIN, Size::new(400.0, 200.0));
            Operation::<()>::container(&mut focus_op, Some(&other_id), bounds, &mut |op| {
                op.focusable(&mut outside, None);
            });
            Operation::<()>::container(&mut focus_op, Some(&target_id), bounds, &mut |op| {
                op.focusable(&mut inside, None);
            });
            assert!(
                !outside.focused,
                "focusable outside target container should be unfocused"
            );
            assert!(
                inside.focused,
                "focusable inside workbench_editor_container_id() must be focused"
            );
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn workbench_preserves_editor_focus_and_right_click_opens_browser() {
        use iced::advanced::widget::tree::{State, Tag, Tree};
        use iced::{Event, Point, Rectangle, Size};

        fn collect_editor_state_ptrs(tree: &Tree, tag: Tag, out: &mut Vec<usize>) {
            if tree.tag == tag {
                if let State::Some(ref b) = tree.state {
                    out.push(&**b as *const dyn std::any::Any as *const () as usize);
                }
            }
            for child in &tree.children {
                collect_editor_state_ptrs(child, tag, out);
            }
        }

        fn find_mouse_areas_right_click_count(tree: &Tree) -> usize {
            let ma_el: Element<'_, Message> =
                mouse_area(Space::new(0, 0))
                    .on_right_press(Message::ToggleWordsExpanded)
                    .into();
            let ma_tag = ma_el.as_widget().tag();
            fn count(t: &Tree, ma_tag: Tag) -> usize {
                let mut n = usize::from(t.tag == ma_tag);
                for c in &t.children {
                    n += count(c, ma_tag);
                }
                n
            }
            count(tree, ma_tag)
        }

        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_focus_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            app.onboarding.status.stage = OnboardingStage::Ready;

            let editor_tag = {
                let editor_el: Element<'_, Message> = text_editor(&app.editor)
                    .highlight_with::<KcatsEmojiHighlighter>((), |_, _| {
                        highlighter::Format::default()
                    })
                    .into();
                editor_el.as_widget().tag()
            };
            let (mut tree, editor_ptr) = {
                let initial_el = app.view();
                let tree = Tree::new(&initial_el);
                let mut initial_ptrs = Vec::new();
                collect_editor_state_ptrs(&tree, editor_tag, &mut initial_ptrs);
                assert_eq!(initial_ptrs.len(), 1, "expected exactly 1 TextEditor in workbench");
                assert!(find_mouse_areas_right_click_count(&tree) >= 1);
                (tree, initial_ptrs[0])
            };

            // 1. Typing 's' opens completions bar: TextEditor state MUST NOT be recreated!
            let _ = app.update(Message::EditorAction(text_editor::Action::Edit(
                text_editor::Edit::Insert('s'),
            )));
            assert!(!app.completions.is_empty());
            tree.diff(&app.view());
            let mut ptrs_after_s = Vec::new();
            collect_editor_state_ptrs(&tree, editor_tag, &mut ptrs_after_s);
            assert_eq!(
                ptrs_after_s,
                vec![editor_ptr],
                "typing 's' to open completions must NOT recreate TextEditor widget state"
            );

            // 2. Accepting completion closes completions bar: TextEditor state MUST remain intact!
            let _ = app.update(Message::AcceptSelectedCompletion);
            assert!(app.completions.is_empty());
            tree.diff(&app.view());
            let mut ptrs_after_tab = Vec::new();
            collect_editor_state_ptrs(&tree, editor_tag, &mut ptrs_after_tab);
            assert_eq!(
                ptrs_after_tab,
                vec![editor_ptr],
                "Tab completion must NOT recreate TextEditor widget state"
            );

            // 3. Expanding [spec] grid + inspecting word chip + opening top drawer all preserve editor state!
            let _ = app.update(Message::ToggleWordsExpanded);
            assert!(app.words_expanded);
            tree.diff(&app.view());
            let mut ptrs_expanded = Vec::new();
            collect_editor_state_ptrs(&tree, editor_tag, &mut ptrs_expanded);
            assert_eq!(ptrs_expanded, vec![editor_ptr]);

            let first_word = app.suggested_words.first().map(|w| w.word.clone()).unwrap();
            let _ = app.update(Message::InspectWord(first_word.clone()));
            assert_eq!(app.inspected_word.as_deref(), Some(first_word.as_str()));
            tree.diff(&app.view());
            let mut ptrs_inspect = Vec::new();
            collect_editor_state_ptrs(&tree, editor_tag, &mut ptrs_inspect);
            assert_eq!(ptrs_inspect, vec![editor_ptr]);

            let _ = app.update(Message::ToggleDrawer(TopDrawer::Mesh));
            tree.diff(&app.view());
            let mut ptrs_drawer = Vec::new();
            collect_editor_state_ptrs(&tree, editor_tag, &mut ptrs_drawer);
            assert_eq!(ptrs_drawer, vec![editor_ptr]);

            // 4. Evaluating when active weave transitions inspected_tree None -> Some & toggling inspector preserve editor state!
            app.active_weave_id = Some("workspace".to_string());
            let _ = app.update(Message::RunWord("1".to_string()));
            assert!(app.inspected_tree.is_some());
            tree.diff(&app.view());
            let mut ptrs_insp_tree = Vec::new();
            collect_editor_state_ptrs(&tree, editor_tag, &mut ptrs_insp_tree);
            assert_eq!(
                ptrs_insp_tree,
                vec![editor_ptr],
                "opening workbench inspector pane after RunWord must NOT recreate TextEditor widget state"
            );

            let _ = app.update(Message::ToggleWorkbenchInspector);
            tree.diff(&app.view());
            let mut ptrs_toggle_insp = Vec::new();
            collect_editor_state_ptrs(&tree, editor_tag, &mut ptrs_toggle_insp);
            assert_eq!(
                ptrs_toggle_insp,
                vec![editor_ptr],
                "ToggleWorkbenchInspector must NOT recreate TextEditor widget state"
            );

            // Clicking same inspected word toggles it closed
            let _ = app.update(Message::InspectWord(first_word));
            assert_eq!(app.inspected_word, None);

            // MouseArea wrapping TextEditor captures ButtonPressed(Right) cleanly
            let bounds = Rectangle::new(Point::ORIGIN, Size::new(300.0, 120.0));
            let mut ma_el: iced::advanced::graphics::core::Element<'_, Message, Theme, ()> =
                mouse_area(Space::new(300, 120))
                    .on_right_press(Message::ToggleWordsExpanded)
                    .into();
            let mut ma_tree = Tree::new(&ma_el);
            let ma_node = iced::advanced::layout::Node::new(bounds.size());
            let mut msgs = Vec::new();
            let mut shell = iced::advanced::Shell::new(&mut msgs);
            let mut dummy_clip = iced::advanced::clipboard::Null;
            let status = ma_el.as_widget_mut().on_event(
                &mut ma_tree,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
                iced::advanced::Layout::new(&ma_node),
                mouse::Cursor::Available(Point::new(50.0, 50.0)),
                &(),
                &mut dummy_clip,
                &mut shell,
                &bounds,
            );
            assert_eq!(status, iced::event::Status::Captured);
            assert!(matches!(msgs.as_slice(), [Message::ToggleWordsExpanded]));
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn audio_player_single_lockout_speed_seek_and_no_auto_advance() {
        let mut player = AudioPlayer::new_simulated_for_test();
        assert!(!player.is_active());
        assert!(player.active_view().is_none());
        assert!((player.playback_speed() - 1.0).abs() < 0.01);

        // Speed can be cycled even while idle and sticks across subsequent clips
        player.cycle_speed();
        assert!((player.playback_speed() - 1.5).abs() < 0.05);
        player.cycle_speed();
        assert!((player.playback_speed() - 2.0).abs() < 0.05);

        // Start clip A -> inherits sticky 2.0x speed
        player
            .play_or_toggle("clip_a".to_string(), vec![1, 2, 3], 4_000)
            .unwrap();
        assert!(player.is_active());
        let view_a = player.active_view().expect("clip_a active");
        assert_eq!(view_a.audio_id, "clip_a");
        assert!((view_a.speed - 2.0).abs() < 0.05);

        // Starting clip B enforces strict single-player lockout and keeps sticky 2.0x speed
        player
            .play_or_toggle("clip_b".to_string(), vec![4, 5, 6], 6_000)
            .unwrap();
        let view_b = player.active_view().expect("clip_b active");
        assert_eq!(view_b.audio_id, "clip_b");
        assert!(view_b.playing);
        assert!((view_b.speed - 2.0).abs() < 0.05);

        // Speed cycles live mid-playback 2x -> 1x -> 1.5x
        player.cycle_speed();
        assert!((player.playback_speed() - 1.0).abs() < 0.05);
        assert!((player.active_view().unwrap().speed - 1.0).abs() < 0.05);
        player.cycle_speed();
        assert!((player.playback_speed() - 1.5).abs() < 0.05);
        assert!((player.active_view().unwrap().speed - 1.5).abs() < 0.05);

        // Seek to 50% (3_000 ms) preserves sticky speed
        player
            .seek_fraction("clip_b".to_string(), None, 6_000, 0.5)
            .unwrap();
        let after_seek = player.active_view().unwrap();
        assert_eq!(after_seek.position_ms, 3_000);
        assert!((after_seek.progress - 0.5).abs() < 0.02);
        assert!((after_seek.speed - 1.5).abs() < 0.05);

        // Advancing past EOF stops cleanly without auto-advancing, keeping sticky speed
        player.advance_for_test(std::time::Duration::from_millis(4_000));
        assert!(!player.is_active());
        assert!(player.active_view().is_none());
        assert!((player.playback_speed() - 1.5).abs() < 0.05);

        // Seeking into unloaded clip C inherits sticky 1.5x speed
        player
            .seek_fraction("clip_c".to_string(), Some(vec![7, 8, 9]), 2_000, 0.25)
            .unwrap();
        let view_c = player.active_view().expect("clip_c active");
        assert_eq!(view_c.audio_id, "clip_c");
        assert_eq!(view_c.position_ms, 500);
        assert!((view_c.speed - 1.5).abs() < 0.05);

        // Explicit stop preserves sticky speed
        player.stop();
        assert!(!player.is_active());
        assert!(player.active_view().is_none());
        assert!((player.playback_speed() - 1.5).abs() < 0.05);
    }

    #[test]
    fn doc_anchor_jump_finds_offset_through_modal_opaque_and_scrollable() {
        use iced::advanced::layout::Limits;
        use iced::advanced::widget::tree::Tree;
        use iced::Size;

        let scroll_id = DocScope::Reader.scrollable_id();
        let target_id = md_anchor_container_id(DocScope::Reader, "doc_anchor_test", 7);

        let el: iced::advanced::graphics::core::Element<'_, Message, Theme, ()> = stack![
            Space::new(400.0, 300.0),
            opaque(
                scrollable(
                    self::column![
                        Space::new(300.0, 600.0),
                        container(Space::new(300.0, 40.0)).id(target_id.clone()),
                        Space::new(300.0, 400.0),
                    ]
                    .width(Length::Fill),
                )
                .id(scroll_id.clone())
                .height(Length::Fixed(300.0)),
            ),
        ]
        .into();

        let mut tree = Tree::new(&el);
        let limits = Limits::new(Size::ZERO, Size::new(400.0, 300.0));
        let layout_node = el.as_widget().layout(&mut tree, &(), &limits);

        let mut op = FindDocAnchorOffset::new(scroll_id.clone().into(), target_id.into());
        el.as_widget().operate(
            &mut tree,
            iced::advanced::Layout::new(&layout_node),
            &(),
            &mut operation::black_box(&mut op),
        );

        let offset_y = match op.finish() {
            operation::Outcome::Some(Some(y)) => y,
            other => panic!("expected Some(Some(y)) anchor offset, got {:?}", other),
        };
        assert!(
            (offset_y - 592.0).abs() < 1.0,
            "expected anchor offset ~592.0 (600 - 8 margin), got {offset_y}"
        );

        let mut scroll_op = operation::scrollable::scroll_to::<()>(
            scroll_id.into(),
            scrollable::AbsoluteOffset { x: 0.0, y: offset_y },
        );
        el.as_widget().operate(
            &mut tree,
            iced::advanced::Layout::new(&layout_node),
            &(),
            &mut operation::black_box(&mut scroll_op),
        );

        // Exercise JumpToDocAnchor in SubverseDesktop::update for found & missing anchors
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_anchor_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let _task_found = app.update(Message::UiTreeAction(UiAction::JumpToDocAnchor {
                scope: DocScope::Reader,
                doc_id: "doc_anchor_test".to_string(),
                anchor: "org74a729c".to_string(),
                target_block_idx: Some(7),
            }));
            assert_eq!(app.status_note, None);

            let _task_missing = app.update(Message::UiTreeAction(UiAction::JumpToDocAnchor {
                scope: DocScope::Reader,
                doc_id: "doc_anchor_test".to_string(),
                anchor: "missing-sec".to_string(),
                target_block_idx: None,
            }));
            assert!(app
                .status_note
                .as_deref()
                .unwrap_or("")
                .contains("missing-sec"));
        });
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn weave_feed_scroll_up_from_bottom_preserves_state_across_overlays_and_toasts() {
        use iced::advanced::layout::Limits;
        use iced::advanced::widget::tree::{self, Tree};
        use iced::advanced::{Clipboard, Layout, Shell};
        use iced::{Event, Size, Vector};

        struct DummyClipboard;
        impl Clipboard for DummyClipboard {
            fn read(&self, _kind: iced::advanced::clipboard::Kind) -> Option<String> {
                None
            }
            fn write(&mut self, _kind: iced::advanced::clipboard::Kind, _contents: String) {}
        }

        struct QueryScrollTranslation {
            target_id: WidgetId,
            found: Option<Vector>,
        }
        impl Operation<Option<Vector>> for QueryScrollTranslation {
            fn scrollable(
                &mut self,
                _state: &mut dyn operation::Scrollable,
                id: Option<&WidgetId>,
                _bounds: Rectangle,
                _content_bounds: Rectangle,
                translation: Vector,
            ) {
                if id == Some(&self.target_id) {
                    self.found = Some(translation);
                }
            }
            fn container(
                &mut self,
                _id: Option<&WidgetId>,
                _bounds: Rectangle,
                operate_on_children: &mut dyn FnMut(&mut dyn Operation<Option<Vector>>),
            ) {
                operate_on_children(self);
            }
            fn finish(&self) -> operation::Outcome<Option<Vector>> {
                operation::Outcome::Some(self.found)
            }
        }

        // 1. Verify pixel-level wheel scroll up from bottom across flat `stack![items_body]`
        //    overlay appearance/disappearance (reproducing the exact Emitt weave scroll jump).
        let build_feed_area =
            |show_mode_pill: bool,
             show_jump_pill: bool|
             -> iced::advanced::graphics::core::Element<'static, Message, Theme, ()> {
                let feed: iced::advanced::graphics::core::Element<'static, Message, Theme, ()> =
                    scrollable(
                        self::column![
                            Space::new(360.0, 600.0),
                            Space::new(360.0, 600.0),
                            Space::new(360.0, 600.0),
                        ]
                        .width(Length::Fill),
                    )
                    .id(DocScope::WeaveFeed.scrollable_id())
                    .on_scroll(Message::WeaveFeedScrolled)
                    .height(Length::Fill)
                    .into();
                let mode_overlay = show_mode_pill.then(|| {
                    container(opaque(container(Space::new(48.0, 24.0))))
                        .width(Length::Fill)
                        .height(Length::Fill)
                });
                let jump_overlay = show_jump_pill.then(|| {
                    container(Space::new(88.0, 28.0))
                        .width(Length::Fill)
                        .height(Length::Fill)
                });
                stack![feed]
                    .push_maybe(mode_overlay)
                    .push_maybe(jump_overlay)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into()
            };

        let read_translation_y =
            |el: &iced::advanced::graphics::core::Element<'static, Message, Theme, ()>,
             tree: &mut Tree,
             limits: &Limits|
             -> f32 {
                let node = el.as_widget().layout(tree, &(), limits);
                let mut q = QueryScrollTranslation {
                    target_id: DocScope::WeaveFeed.scrollable_id().into(),
                    found: None,
                };
                el.as_widget().operate(
                    tree,
                    Layout::new(&node),
                    &(),
                    &mut operation::black_box(&mut q),
                );
                match q.finish() {
                    operation::Outcome::Some(Some(v)) => v.y,
                    other => panic!("expected weave feed scrollable translation, got {other:?}"),
                }
            };

        let limits = Limits::new(Size::ZERO, Size::new(400.0, 300.0));
        // Content is 1800px tall in a 300px viewport -> max scroll offset is 1500px.
        let mut el = build_feed_area(true, false);
        let mut feed_tree = Tree::new(&el);
        let layout_node = el.as_widget().layout(&mut feed_tree, &(), &limits);
        let mut snap_end = operation::scrollable::snap_to::<()>(
            DocScope::WeaveFeed.scrollable_id().into(),
            scrollable::RelativeOffset::END,
        );
        el.as_widget().operate(
            &mut feed_tree,
            Layout::new(&layout_node),
            &(),
            &mut operation::black_box(&mut snap_end),
        );
        assert!(
            (read_translation_y(&el, &mut feed_tree, &limits) - 1500.0).abs() < 0.5,
            "expected snapped bottom translation 1500.0"
        );

        // Scroll up slightly (2 wheel lines = 120px > 72px threshold -> jump pill appears).
        let mut published = Vec::new();
        let mut shell = Shell::new(&mut published);
        let mut cb = DummyClipboard;
        let layout_node = el.as_widget().layout(&mut feed_tree, &(), &limits);
        let _ = el.as_widget_mut().on_event(
            &mut feed_tree,
            Event::Mouse(mouse::Event::WheelScrolled {
                delta: mouse::ScrollDelta::Lines { x: 0.0, y: 2.0 },
            }),
            Layout::new(&layout_node),
            mouse::Cursor::Available(Point::new(180.0, 150.0)),
            &(),
            &mut cb,
            &mut shell,
            &Rectangle::with_size(Size::new(400.0, 300.0)),
        );
        assert_eq!(published.len(), 1, "expected WeaveFeedScrolled message");

        // Now verify full `SubverseDesktop::update` + `SubverseDesktop::view()` widget-tree diffing!
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_scroll_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            let wid = "peer:emitt".to_string();
            let mk_item = |id: &str, txt: &str| subverse_core::WeaveItem {
                id: id.to_string(),
                content: subverse_core::UiTree {
                    root: 0,
                    nodes: vec![subverse_core::UiNode {
                        id: 0,
                        kind: UiKind::Text {
                            value: txt.to_string(),
                            monospace: false,
                        },
                        item_handle: None,
                        item_id: Some(id.to_string()),
                        responds_to: None,
                        response_count: 0,
                        cited_by_count: 0,
                        on_stack: false,
                        sealed_in_tos_stream: false,
                        scope_rollup: None,
                    }],
                },
            };
            let item_a = mk_item("msg-1", "Hello Emitt");
            let item_b = mk_item("msg-2", "Long assistant response");

            app.weaves.push(subverse_core::WeaveSummary {
                weave_id: wid.clone(),
                title: "Emitt".to_string(),
                avatar_glyph: "🤖".to_string(),
                peer_root_address: None,
                has_local_input: true,
                is_anonymous: false,
                provenance: "Trusted peer".to_string(),
                preview: "Long assistant response".to_string(),
                source_count: 2,
                output_count: 1,
                is_running: true,
                is_paused: false,
                is_hidden: false,
                is_deletable: false,
                battery_id: None,
                category: subverse_core::WeaveCategory::Agent,
                notify_predicate: "default".to_string(),
                notify_inherited: true,
                is_muted: false,
                last_notify_error: None,
            });
            app.active_weave_id = Some(wid.clone());
            app.weave_feed_at_bottom = true;
            app.weave_feed_unread_below = 0;
            app.weave_items = vec![item_a.clone(), item_b.clone()];
            app.weave_scope = Some(subverse_core::WeaveScopeView {
                weave_id: wid.clone(),
                focus_id: None,
                breadcrumbs: vec![],
                focused_header: None,
                branch_on_input: false,
                active_mode: CollectionMode::List,
                supports_table: false,
                table_columns: vec![],
                items: vec![item_a.clone(), item_b.clone()],
                collection_tree: None,
            });

            // Feed the real `WeaveFeedScrolled` event into `app.update` and diff `build_feed_area`.
            let scroll_msg = published.remove(0);
            let _ = app.update(scroll_msg);
            assert!(
                !app.weave_feed_at_bottom,
                "scrolling 120px above bottom must mark weave_feed_at_bottom = false"
            );

            let el_after_up = build_feed_area(true, !app.weave_feed_at_bottom);
            feed_tree.diff(&el_after_up);
            let y_after_up = read_translation_y(&el_after_up, &mut feed_tree, &limits);
            assert!(
                (y_after_up - 1380.0).abs() < 0.5,
                "expected scroll offset to stay at 1380.0 (not jump to 0.0), got {y_after_up}"
            );

            // Also verify `scrollable::State` heap allocation identity inside the FULL `app.view()`
            // across all dynamic UI transitions!
            let probe_scroll: Element<'_, Message> = scrollable(Space::new(1.0, 1.0)).into();
            let scrollable_tag = Tree::new(probe_scroll.as_widget()).tag;
            let probe_mouse_area: Element<'_, Message> = mouse_area(Space::new(1.0, 1.0)).into();
            let mouse_area_tag = Tree::new(probe_mouse_area.as_widget()).tag;

            let weave_feed_state_ptr = |root: &Tree| -> usize {
                // Path: root_stack -> [0] base_root (root_col) -> [3] pane_grid
                //       -> Inspector pane Content (the unique pane whose body root is `mouse_area`)
                //       -> [0] body (mouse_area) -> [0] weave_inner
                //       -> [1] items_area (Stack) -> [0] Scrollable(WeaveFeed)
                let inspector_content = root.children[0].children[3]
                    .children
                    .iter()
                    .find(|c| c.children.first().is_some_and(|b| b.tag == mouse_area_tag))
                    .expect("IdePane::Inspector content in pane_grid");
                let inspector_body = &inspector_content.children[0];
                let weave_scroll = &inspector_body.children[0].children[1].children[0];
                assert_eq!(
                    weave_scroll.tag, scrollable_tag,
                    "expected WeaveFeed Scrollable at stable widget-tree path"
                );
                match &weave_scroll.state {
                    tree::State::Some(boxed) => (&**boxed as *const dyn std::any::Any) as *const () as usize,
                    tree::State::None => panic!("expected stateful Scrollable node"),
                }
            };

            // Start at bottom (`weave_feed_at_bottom = true`, no jump pill)
            app.weave_feed_at_bottom = true;
            app.weave_feed_unread_below = 0;
            let mut app_tree = {
                let initial_view = app.view();
                Tree::new(initial_view.as_widget())
            };
            let initial_ptr = weave_feed_state_ptr(&app_tree);
            assert_ne!(initial_ptr, 0);

            let assert_preserved = |app: &SubverseDesktop, tree: &mut Tree, step: &str| {
                let v = app.view();
                tree.diff(v.as_widget());
                let ptr = weave_feed_state_ptr(tree);
                assert_eq!(
                    ptr, initial_ptr,
                    "WeaveFeed scrollable::State was destroyed/recreated during transition: {step}"
                );
            };

            // (a) Scroll up slightly from bottom -> jump pill ("↓ Latest") appears
            app.weave_feed_at_bottom = false;
            assert_preserved(&app, &mut app_tree, "scroll up from bottom (show jump pill)");

            // (b) New message arrives while scrolled up -> pill updates to "↓ 2 new messages"
            app.weave_feed_unread_below = 2;
            assert_preserved(&app, &mut app_tree, "unread count pill while scrolled up");

            // (c) Scroll back down to bottom -> jump pill disappears
            app.weave_feed_at_bottom = true;
            app.weave_feed_unread_below = 0;
            assert_preserved(&app, &mut app_tree, "scroll back to bottom (hide jump pill)");

            // (d) 1-item weave (no List|Grid mode pill) -> 2-item weave (mode pill appears)
            if let Some(ref mut s) = app.weave_scope {
                s.items = vec![item_a.clone()];
            }
            app.weave_items = vec![item_a.clone()];
            assert_preserved(&app, &mut app_tree, "1-item weave without mode overlay");
            if let Some(ref mut s) = app.weave_scope {
                s.items = vec![item_a.clone(), item_b.clone()];
            }
            app.weave_items = vec![item_a, item_b];
            assert_preserved(&app, &mut app_tree, "2-item weave with mode overlay");

            // (e) Scope breadcrumb bar toggles (`branch_on_input`)
            if let Some(ref mut s) = app.weave_scope {
                s.branch_on_input = true;
            }
            assert_preserved(&app, &mut app_tree, "show scope nav bar");
            if let Some(ref mut s) = app.weave_scope {
                s.branch_on_input = false;
            }
            assert_preserved(&app, &mut app_tree, "hide scope nav bar");

            // (f) Dragging a stack pill (shows weave drag banner + root drag ghost)
            app.stack.push(StackPill {
                index: 0,
                type_name: "Text".to_string(),
                type_hue: 180,
                summary: "\"hello\"".to_string(),
                is_container: false,
                is_append_only: false,
                can_send_to_weave: true,
            });
            app.stack_drag = Some(StackDragState {
                slot: 0,
                origin: Some(Point::new(50.0, 600.0)),
                current: Some(Point::new(400.0, 220.0)),
                active: true,
            });
            assert_preserved(&app, &mut app_tree, "active stack drag banner + ghost");
            app.stack_drag = None;
            assert_preserved(&app, &mut app_tree, "end stack drag");

            // (g) Copy toast appears and clears at root level
            let _ = app.update(Message::CopyText("snippet".to_string(), "hello".to_string()));
            assert!(app.copy_toast.is_some());
            assert_preserved(&app, &mut app_tree, "show copy_toast overlay");
            app.copy_toast = None;
            assert_preserved(&app, &mut app_tree, "clear copy_toast overlay");

            // (h) Peek ID modal and Doc Composer modal open and close
            app.peek_id = Some(PeekIdState {
                label: "Emitt Root ID".to_string(),
                raw_id: "sv1testroot".to_string(),
                show_portrait: true,
            });
            assert_preserved(&app, &mut app_tree, "open peek_id modal");
            app.peek_id = None;
            assert_preserved(&app, &mut app_tree, "close peek_id modal");

            let _ = app.update(Message::OpenDocComposer);
            assert!(app.doc_composer.is_some());
            assert_preserved(&app, &mut app_tree, "open doc_composer modal");
            let _ = app.update(Message::CloseDocComposer);
            assert_preserved(&app, &mut app_tree, "close doc_composer modal");

            // (i) Read-only persona status toggle (`allow_local_write` true -> false -> true)
            app.active_weave_persona_status = Some(subverse_core::WeavePersonaStatus {
                weave_id: wid.clone(),
                owner: None,
                linked_personas: vec![],
                active_persona: PersonaBadgeInfo {
                    root_address: app.active_persona.root_address.clone(),
                    display_name: app.active_persona.display_name.clone(),
                    avatar_glyph: app.active_persona.avatar_glyph.clone(),
                    is_anonymous: app.active_persona.is_anonymous,
                },
                writable_by_active: false,
            });
            assert_preserved(&app, &mut app_tree, "switch weave to read-only persona");
            app.active_weave_persona_status = None;
            assert_preserved(&app, &mut app_tree, "switch weave back to writable persona");
        });
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn desktop_document_composer_reader_voice_note_stack_and_responds_to_flow() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_rich_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            // 1. Open Document Composer, test live Split Preview & save Document -> Stack (ToS)
            let _ = app.update(Message::OpenDocComposer);
            assert!(app.doc_composer.is_some());
            let _ = app.update(Message::DocComposerTitleChanged("Field Notes".to_string()));
            let _ = app.update(Message::DocComposerInsertSnippet(
                "# Field Notes\n\nCopy link [Site](https://example.org) and ![Track](https://evil.example/a.png)"
                    .to_string(),
            ));
            let _ = app.view();

            let _ = app.update(Message::SaveDocumentToStack);
            assert!(app.doc_composer.is_none());
            assert_eq!(app.last_error, None);
            assert_eq!(app.stack.len(), 1);
            assert_eq!(app.stack[0].type_name, "Document");

            // 2. Create "My Blog" stream + view-stream weave, drop Document into it, toggle Full Posts
            let _ = app.update(Message::RunWord(
                r#""My Blog" stream 👥 weave"#.to_string(),
            ));
            assert_eq!(app.last_error, None);
            let _ = app.update(Message::DropStackSlot(0));
            assert_eq!(app.stack.len(), 2);
            let _ = app.update(Message::MoveStackSlot { from: 1, to: 0 });
            let _ = app.update(Message::PutTosInto(1));
            assert_eq!(app.last_error, None);

            let blog_wid = app
                .weaves
                .iter()
                .find(|w| w.title == "My Blog")
                .expect("My Blog weave")
                .weave_id
                .clone();
            for _ in 0..30 {
                if !app.node.weave_items(blog_wid.clone()).is_empty() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(60)).await;
            }
            let _ = app.update(Message::SelectWeave(blog_wid.clone()));
            assert_eq!(app.weave_items.len(), 1);
            let _ = app.view();

            let _ = app.update(Message::ToggleWeaveDocExpand(blog_wid.clone()));
            assert!(app.expanded_doc_weaves.contains(&blog_wid));
            let _ = app.view();

            // 3. Open Document Reader modal & test copy-only external link action
            let doc_root = &app.weave_items[0].content.nodes[app.weave_items[0].content.root as usize];
            let (doc_id, doc_handle) = match &doc_root.kind {
                UiKind::Document { doc_id, .. } => (doc_id.clone(), doc_root.item_handle.clone()),
                other => panic!("expected Document in blog weave, got {other:?}"),
            };
            let _ = app.update(Message::UiTreeAction(UiAction::OpenDocumentReader {
                item_handle: doc_handle.clone(),
                doc_id: doc_id.clone(),
            }));
            assert!(app.doc_reader.is_some());
            let _ = app.view();

            let _ = app.update(Message::UiTreeAction(UiAction::CopyExternalUrl(
                "https://example.org".to_string(),
            )));
            assert!(app
                .status_note
                .as_deref()
                .unwrap_or("")
                .contains("clipboard"));

            // 4. Ingest synthetic voice note straight to ToS & send Stack #0 as response to Document
            let pcm: Vec<i16> = (0..4_000)
                .map(|i| ((i as f32 * 0.1).sin() * 8_000.0) as i16)
                .collect();
            assert!(app
                .node
                .ingest_voice_note_pcm("Reply Audio".to_string(), 16_000, pcm)
                .ok);
            app.refresh_stack_and_suggestions();
            assert_eq!(app.stack[0].type_name, "Audio");

            let _ = app.update(Message::UiTreeAction(UiAction::StartRespond {
                item_handle: doc_handle.expect("doc handle"),
                summary: "Field Notes".to_string(),
            }));
            assert!(app.response_draft.is_some());
            let stream_idx = app
                .response_draft
                .as_ref()
                .unwrap()
                .targets
                .iter()
                .position(|t| t.kind == "stack_stream")
                .expect("stack_stream response target");
            let _ = app.update(Message::SelectResponseTarget(stream_idx));
            let _ = app.view();
            let _ = app.update(Message::SubmitStackTosResponse);
            assert!(app.response_draft.is_none());
            assert_eq!(app.last_error, None);

            // 5. Open Relations modal and render cleanly
            let _ = app.update(Message::UiTreeAction(UiAction::OpenRelationsModal {
                target_id: doc_id,
                target_title: "Field Notes".to_string(),
            }));
            assert!(app.relations_modal.is_some());
            assert_eq!(app.relations_modal.as_ref().unwrap().view.responses.len(), 1);
            let _ = app.view();
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn shared_stream_capability_renders_plus_stack_and_taps_to_stack() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_stream_tap_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            let _ = app.update(Message::RunWord(
                r#"node [weaves room] 🔍 "party" ask 📤 •🗑️"#.to_string(),
            ));
            assert_eq!(app.last_error, None);
            let _ = app.update(Message::DropStackSlot(0));
            let _ = app.update(Message::RunWord(r#""Alice Blog" stream"#.to_string()));
            assert_eq!(app.last_error, None);
            let send_res = app.node.send_stack_slot_to_weave(0, "party".to_string());
            assert!(
                send_res.ok,
                "send_stack_slot_to_weave failed: {:?}",
                send_res.error_message
            );
            app.refresh_stack_and_suggestions();
            assert!(app.stack.is_empty());

            let mut cap_handle: Option<String> = None;
            for _ in 0..30 {
                let items = app.node.weave_items("party".to_string());
                if let Some(last) = items.last() {
                    let t = &last.content;
                    if let UiKind::Message { content_node, .. } = &t.nodes[t.root as usize].kind {
                        let inner = &t.nodes[*content_node as usize];
                        if matches!(inner.kind, UiKind::StreamView { .. }) {
                            cap_handle = inner.item_handle.clone();
                            break;
                        }
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(60)).await;
            }
            let handle = cap_handle.expect("StreamView node must carry item_handle");
            let _ = app.update(Message::SelectWeave("party".to_string()));
            let _ = app.view();

            let _ = app.update(Message::UiTreeAction(UiAction::TapHandle(handle)));
            assert_eq!(app.stack.len(), 1);
            assert_eq!(app.stack[0].type_name, "Stream");
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn dropped_ods_and_md_route_to_file_attachment_and_document() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_files_test_{ns}"));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let ods_path = tmp_dir.join("budget.ods");
        std::fs::write(&ods_path, b"PK\x03\x04desktop-ods-test").unwrap();

        let md_path = tmp_dir.join("notes.md");
        std::fs::write(&md_path, b"# Notes Heading\n\nBody text.\n").unwrap();

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            let _ = app.update(Message::ImageFileDropped(ods_path.clone()));
            assert_eq!(app.last_error, None);
            assert_eq!(app.stack.len(), 1);
            assert_eq!(app.stack[0].type_name, "File");
            let tree = app.inspected_tree.as_ref().expect("inspect budget.ods");
            assert!(matches!(
                tree.nodes[tree.root as usize].kind,
                UiKind::FileAttachment {
                    ref filename,
                    open_blocked: false,
                    ..
                } if filename == "budget.ods"
            ));
            let _ = app.view();

            let _ = app.update(Message::ImageFileDropped(md_path.clone()));
            assert_eq!(app.last_error, None);
            assert_eq!(app.stack.len(), 2);
            assert_eq!(app.stack[0].type_name, "Document");
            let doc_tree = app.inspected_tree.as_ref().expect("inspect notes.md");
            assert!(matches!(
                doc_tree.nodes[doc_tree.root as usize].kind,
                UiKind::Document { ref title, .. } if title == "Notes Heading"
            ));
            let _ = app.view();
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn starter_weaves_and_lifecycle_ui_flow() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_lifecycle_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            assert!(app.weaves.is_empty());
            assert!(!app.starter_weaves.is_empty());
            assert!(!app.show_starter_weaves);

            // Toggle Starter Weaves catalog open and install Blog Posts.
            let _ = app.update(Message::ToggleStarterWeaves);
            assert!(app.show_starter_weaves);
            let _ = app.view();

            let _ = app.update(Message::EnableBatteryWeave("blog_posts".to_string()));
            assert_eq!(app.last_error, None);
            assert_eq!(app.active_weave_id.as_deref(), Some("battery_blog_posts"));
            let w = app
                .weaves
                .iter()
                .find(|w| w.weave_id == "battery_blog_posts")
                .expect("battery_blog_posts added");
            assert!(w.is_running);
            assert!(w.is_deletable);
            assert!(!w.is_hidden);
            assert!(app
                .starter_weaves
                .iter()
                .any(|s| s.battery_id == "blog_posts" && s.installed));
            let _ = app.view();

            // Hide weave: moves to hidden section while keeping it running.
            let _ = app.update(Message::SetWeaveHidden(
                "battery_blog_posts".to_string(),
                true,
            ));
            assert_eq!(app.last_error, None);
            let w_hidden = app
                .weaves
                .iter()
                .find(|w| w.weave_id == "battery_blog_posts")
                .unwrap();
            assert!(w_hidden.is_hidden);
            assert!(w_hidden.is_running);
            let _ = app.update(Message::ToggleHiddenWeaves);
            assert!(app.show_hidden_weaves);
            let _ = app.view();

            let _ = app.update(Message::SetWeaveHidden(
                "battery_blog_posts".to_string(),
                false,
            ));
            assert!(!app
                .weaves
                .iter()
                .find(|w| w.weave_id == "battery_blog_posts")
                .unwrap()
                .is_hidden);

            // Halt via REPL `weave-task halt` -> `!is_running`, then restart via UI `ResumeWeave`.
            let _ = app.update(Message::RunWord(
                r#"node [weaves task] 🔍 "battery_blog_posts" ask 📤 •🗑️ halt"#.to_string(),
            ));
            assert_eq!(app.last_error, None);
            let _ = app.update(Message::DropStackSlot(0));
            assert!(!app
                .weaves
                .iter()
                .find(|w| w.weave_id == "battery_blog_posts")
                .unwrap()
                .is_running);
            let _ = app.view();

            let _ = app.update(Message::ResumeWeave("battery_blog_posts".to_string()));
            assert_eq!(app.last_error, None);
            assert!(
                app.weaves
                    .iter()
                    .find(|w| w.weave_id == "battery_blog_posts")
                    .unwrap()
                    .is_running
            );

            // Two-step Delete confirmation: request -> cancel preserves; request -> confirm deletes.
            let _ = app.update(Message::RequestDeleteWeave("battery_blog_posts".to_string()));
            assert_eq!(
                app.confirm_delete_weave.as_deref(),
                Some("battery_blog_posts")
            );
            let _ = app.view();
            let _ = app.update(Message::CancelDeleteWeave);
            assert_eq!(app.confirm_delete_weave, None);
            assert!(app
                .weaves
                .iter()
                .any(|w| w.weave_id == "battery_blog_posts"));

            let _ = app.update(Message::RequestDeleteWeave("battery_blog_posts".to_string()));
            let _ = app.update(Message::ConfirmDeleteWeave("battery_blog_posts".to_string()));
            assert_eq!(app.last_error, None);
            assert_eq!(app.confirm_delete_weave, None);
            assert_eq!(app.active_weave_id, None);
            assert!(!app
                .weaves
                .iter()
                .any(|w| w.weave_id == "battery_blog_posts"));
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn id_badge_click_long_press_cancel_and_right_click_behave_cleanly() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_id_badge_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let sample_id = "sv_root_k9XmP2qR7vL4nW8yB3jT6cF1dH5zA0eN".to_string();

            // 1. Short click copies without opening peek modal
            let _ = app.update(Message::IdBadge(visual_hash::IdBadgeAction::PressStart {
                label: "Subverse Root ID".to_string(),
                raw_id: sample_id.clone(),
                show_portrait: true,
            }));
            assert!(app.active_id_press.is_some());
            let _ = app.update(Message::IdBadge(visual_hash::IdBadgeAction::PressRelease));
            assert!(app.active_id_press.is_none());
            assert_eq!(app.peek_id, None);
            assert_eq!(
                app.status_note.as_deref(),
                Some("✓ Copied Subverse Root ID")
            );
            assert_eq!(
                app.copy_toast.as_ref().map(|(_, s)| s.as_str()),
                Some("✓ Copied Subverse Root ID")
            );
            let _ = app.view();

            let toast_seq = app.copy_toast.as_ref().unwrap().0;
            let _ = app.update(Message::ClearCopyToast(toast_seq));
            assert_eq!(app.copy_toast, None);

            // 2. Long press opens peek modal, subsequent PressRelease does not dismiss or overwrite
            app.status_note = None;
            let _ = app.update(Message::IdBadge(visual_hash::IdBadgeAction::PressStart {
                label: "Subverse Root ID".to_string(),
                raw_id: sample_id.clone(),
                show_portrait: true,
            }));
            let press_seq = app.id_press_seq;
            let _ = app.update(Message::IdBadgeLongPressFired(press_seq));
            assert!(app.active_id_press.is_none());
            assert_eq!(
                app.peek_id,
                Some(PeekIdState {
                    label: "Subverse Root ID".to_string(),
                    raw_id: sample_id.clone(),
                    show_portrait: true,
                })
            );
            let _ = app.update(Message::IdBadge(visual_hash::IdBadgeAction::PressRelease));
            assert!(app.peek_id.is_some());
            assert_eq!(app.status_note, None);
            let _ = app.view();

            // Copy from peek modal and close via Esc (CloseLightbox)
            let _ = app.update(Message::CopyPeekId);
            assert_eq!(
                app.status_note.as_deref(),
                Some("✓ Copied Subverse Root ID")
            );
            let _ = app.update(Message::CloseLightbox);
            assert_eq!(app.peek_id, None);

            // 3. Drag-off cancel suppresses both copy and long press
            app.status_note = None;
            app.copy_toast = None;
            let _ = app.update(Message::IdBadge(visual_hash::IdBadgeAction::PressStart {
                label: "Stream ID".to_string(),
                raw_id: "stream_abc123".to_string(),
                show_portrait: false,
            }));
            let canceled_seq = app.id_press_seq;
            let _ = app.update(Message::IdBadge(visual_hash::IdBadgeAction::PressCancel));
            assert!(app.active_id_press.is_none());
            let _ = app.update(Message::IdBadgeLongPressFired(canceled_seq));
            assert_eq!(app.peek_id, None);
            assert_eq!(app.status_note, None);

            // 4. Right-click opens peek modal immediately and ClosePeekId dismisses it
            let _ = app.update(Message::IdBadge(visual_hash::IdBadgeAction::RightClick {
                label: "Local PeerId".to_string(),
                raw_id: "12D3KooWR8qM4nP7xT2vL".to_string(),
                show_portrait: false,
            }));
            assert_eq!(
                app.peek_id,
                Some(PeekIdState {
                    label: "Local PeerId".to_string(),
                    raw_id: "12D3KooWR8qM4nP7xT2vL".to_string(),
                    show_portrait: false,
                })
            );
            let _ = app.view();
            let _ = app.update(Message::ClosePeekId);
            assert_eq!(app.peek_id, None);
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn broker_intro_modal_and_clickable_notification_flow() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_broker_ui_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let _ = app.update(Message::RunWord(
                r#"node [weaves room] 🔍 "room1" ask 📤 •🗑️"#.to_string(),
            ));
            let room_wid = app
                .weaves
                .iter()
                .find(|w| w.title == "room1" || w.weave_id.contains("room1"))
                .map(|w| w.weave_id.clone())
                .unwrap_or_else(|| "room1".to_string());

            // 1. OpenBrokerIntroModal with preselect sets party_a_address cleanly and clears party_b if same
            let _ = app.update(Message::OpenBrokerIntroModal(Some("addr_alice".to_string())));
            assert!(app.onboarding.broker_intro.open);
            assert_eq!(
                app.onboarding.broker_intro.party_a_address.as_deref(),
                Some("addr_alice")
            );
            let _ = app.update(Message::Onboarding(OnboardingAction::BrokerSelectPartyB(
                "addr_bob".to_string(),
            )));
            assert_eq!(
                app.onboarding.broker_intro.party_b_address.as_deref(),
                Some("addr_bob")
            );
            let _ = app.update(Message::Onboarding(OnboardingAction::BrokerSelectPartyA(
                "addr_bob".to_string(),
            )));
            assert_eq!(
                app.onboarding.broker_intro.party_a_address.as_deref(),
                Some("addr_bob")
            );
            assert_eq!(app.onboarding.broker_intro.party_b_address, None);
            let _ = app.view();
            let _ = app.update(Message::Onboarding(OnboardingAction::CloseBrokerIntroModal));
            assert!(!app.onboarding.broker_intro.open);

            // 2. NodeEvent::Notify sets active_notification and OpenNotificationWeave selects + clears
            let _ = app.update(Message::NodeEvent(NodeEvent::Notify {
                notification: NotificationPayload {
                    weave_id: room_wid.clone(),
                    weave_title: "room1".to_string(),
                    avatar_glyph: "💬".to_string(),
                    category: subverse_core::WeaveCategory::Group,
                    sender_name: Some("Alice".to_string()),
                    title: "Alice".to_string(),
                    body: "🔗 Alice wants to introduce you to Carol".to_string(),
                    urgent: false,
                    timestamp_ms: 1,
                },
            }));
            assert!(app.active_notification.is_some());
            let _ = app.view();
            let _ = app.update(Message::OpenNotificationWeave(room_wid.clone()));
            assert_eq!(app.active_weave_id.as_deref(), Some(room_wid.as_str()));
            assert!(app.active_notification.is_none());

            // 3. DismissNotification clears active_notification without navigating
            let _ = app.update(Message::FocusWorkbench);
            let _ = app.update(Message::NodeEvent(NodeEvent::Notify {
                notification: NotificationPayload {
                    weave_id: room_wid.clone(),
                    weave_title: "room1".to_string(),
                    avatar_glyph: "💬".to_string(),
                    category: subverse_core::WeaveCategory::Group,
                    sender_name: None,
                    title: "Notice".to_string(),
                    body: "Hello".to_string(),
                    urgent: false,
                    timestamp_ms: 2,
                },
            }));
            assert!(app.active_notification.is_some());
            let _ = app.update(Message::DismissNotification);
            assert!(app.active_notification.is_none());

            // 4. UiAction::OpenWeave navigates to target weave
            let _ = app.update(Message::UiTreeAction(UiAction::OpenWeave(room_wid.clone())));
            assert_eq!(app.active_weave_id.as_deref(), Some(room_wid.as_str()));

            // 5. Burst of queued NodeEvents drains & coalesces in a single update() while preserving Notify
            let (tx, rx) = flume::unbounded();
            app.event_rx = rx;
            app.active_notification = None;
            for _ in 0..12 {
                tx.send(NodeEvent::WeaveUpdated {
                    weave_id: "bg_other_weave".to_string(),
                })
                .unwrap();
            }
            tx.send(NodeEvent::WeaveUpdated {
                weave_id: room_wid.clone(),
            })
            .unwrap();
            tx.send(NodeEvent::Notify {
                notification: NotificationPayload {
                    weave_id: room_wid.clone(),
                    weave_title: "room1".to_string(),
                    avatar_glyph: "💬".to_string(),
                    category: subverse_core::WeaveCategory::Group,
                    sender_name: Some("Antigravity".to_string()),
                    title: "Batched".to_string(),
                    body: "Drained together".to_string(),
                    urgent: false,
                    timestamp_ms: 3,
                },
            })
            .unwrap();
            let first = app.event_rx.recv().unwrap();
            let _ = app.update(Message::NodeEvent(first));
            assert!(
                app.event_rx.is_empty(),
                "expected all queued NodeEvents to drain in one coalesced update()"
            );
            assert_eq!(
                app.active_notification.as_ref().map(|n| n.body.as_str()),
                Some("Drained together")
            );
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn multi_persona_desktop_switcher_write_lock_and_global_stack() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_personas_ui_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let primary_root = app.active_persona.root_address.clone();

            // 1. Push global item on ToS and create Primary-owned room weave
            let _ = app.update(Message::RunWord(r#""global_item""#.to_string()));
            assert_eq!(app.stack.len(), 1);
            let _ = app.update(Message::RunWord(
                r#"node [weaves room] 🔍 "room_alpha" ask 📤 •🗑️ 🗑️"#.to_string(),
            ));
            let room_wid = app
                .weaves
                .iter()
                .find(|w| w.title == "room_alpha" || w.weave_id.contains("room_alpha"))
                .expect("room_alpha weave")
                .weave_id
                .clone();
            let _ = app.update(Message::SelectWeave(room_wid.clone()));
            assert_eq!(app.active_weave_id.as_deref(), Some(room_wid.as_str()));
            assert!(
                app.active_weave_persona_status
                    .as_ref()
                    .is_some_and(|s| s.writable_by_active),
                "Primary-owned room_alpha should be writable initially"
            );

            // 2. Create named persona "Work" via drawer UI messages while preserving Single Global Stack
            let _ = app.update(Message::ToggleDrawer(TopDrawer::Identity));
            assert_eq!(app.open_drawer, Some(TopDrawer::Identity));
            let _ = app.update(Message::ToggleNewPersonaForm);
            let _ = app.update(Message::NewPersonaGlyphChanged("💼".to_string()));
            let _ = app.update(Message::NewPersonaNameChanged("Work".to_string()));
            let _ = app.update(Message::CreateNamedPersonaSubmit);
            assert_eq!(app.active_persona.display_name, "Work");
            assert!(
                !app.stack.is_empty() && app.stack[0].summary.contains("global_item"),
                "Single Global Stack must be preserved when minting/switching personas"
            );

            // 3. room_alpha remains selected cleanly, but is read-only locked while acting as "Work"
            assert_eq!(app.active_weave_id.as_deref(), Some(room_wid.as_str()));
            assert!(
                app.active_weave_persona_status
                    .as_ref()
                    .is_some_and(|s| !s.writable_by_active),
                "Primary-owned room_alpha must become read-only while manually acting as Work"
            );
            let _ = app.view();

            let before_count = app.weave_items.len();
            let _ = app.update(Message::InputDraftChanged("blocked draft".to_string()));
            let _ = app.update(Message::SendToWeave);
            assert!(
                app.last_error.as_ref().is_some_and(|e| e.contains("Read-only")),
                "SendToWeave while acting as non-owner should set clear Read-only error, got {:?}",
                app.last_error
            );
            assert_eq!(app.weave_items.len(), before_count);

            // 4. Selecting room_alpha again auto-switches Acting-As back to Primary & restores writes
            let _ = app.update(Message::SelectWeave(room_wid.clone()));
            assert_eq!(app.active_persona.root_address, primary_root);
            assert!(
                app.active_weave_persona_status
                    .as_ref()
                    .is_some_and(|s| s.writable_by_active)
            );
            assert!(
                !app.stack.is_empty() && app.stack[0].summary.contains("global_item"),
                "Global Stack must still remain intact after weave auto-switch"
            );

            // 5. Lazy anonymous persona minting & 2-step QR Introduce modal
            let _ = app.update(Message::CreateAnonymousPersona);
            assert!(app.active_persona.is_anonymous);
            assert!(!app.active_persona.root_published);
            let _ = app.update(Message::OpenIntroduceModal);
            assert!(app.onboarding.qr_modal_open);
            let _ = app.view();
            let _ = app.update(Message::Onboarding(OnboardingAction::CloseQrModal));
            assert!(!app.onboarding.qr_modal_open);

            // Render manual switch chip path back to Primary
            let _ = app.update(Message::SwitchActivePersona(primary_root.clone()));
            assert_eq!(app.active_persona.root_address, primary_root);
            let _ = app.view();
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn new_named_persona_opens_public_profile_modal_and_edit_modal_roundtrips() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_prof_modal_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let _ = app.update(Message::RunWord(r#""keep-me""#.to_string()));
            assert_eq!(app.personas.len(), 1);

            // 1. Clicking + New Persona opens the Public Profile modal in CreateNew mode
            let _ = app.update(Message::ToggleNewPersonaForm);
            assert!(app.onboarding.profile_modal_open);
            assert_eq!(
                app.onboarding.profile_modal_mode,
                ProfileModalMode::CreateNew
            );
            let _ = app.view();

            // Canceling must close the modal and mint nothing
            let _ = app.update(Message::Onboarding(OnboardingAction::CloseProfileModal));
            assert!(!app.onboarding.profile_modal_open);
            assert_eq!(app.personas.len(), 1);

            // 2. Re-open, fill glyph + Display Name + Bio + Email (Public) + Phone (unchecked), and seal
            let _ = app.update(Message::ToggleNewPersonaForm);
            let _ = app.update(Message::Onboarding(OnboardingAction::ProfileGlyphChanged(
                "💼".to_string(),
            )));
            let _ = app.update(Message::Onboarding(OnboardingAction::DisplayNameChanged(
                "Work".to_string(),
            )));
            let _ = app.update(Message::Onboarding(OnboardingAction::BioChanged(
                "Builder".to_string(),
            )));
            let email_idx = app
                .onboarding
                .profile_fields
                .iter()
                .position(|f| f.kind == ProfileFieldKind::Email)
                .expect("default Email field");
            let phone_idx = app
                .onboarding
                .profile_fields
                .iter()
                .position(|f| f.kind == ProfileFieldKind::Phone)
                .expect("default Phone field");
            let _ = app.update(Message::Onboarding(OnboardingAction::FieldValueChanged(
                email_idx,
                "alice@work.example".to_string(),
            )));
            let _ = app.update(Message::Onboarding(OnboardingAction::FieldPublicToggled(
                email_idx, true,
            )));
            let _ = app.update(Message::Onboarding(OnboardingAction::FieldValueChanged(
                phone_idx,
                "+1-555-0199".to_string(),
            )));
            let _ = app.update(Message::Onboarding(OnboardingAction::FieldPublicToggled(
                phone_idx, false,
            )));
            let _ = app.update(Message::Onboarding(OnboardingAction::CompleteProfile));

            assert!(!app.onboarding.profile_modal_open);
            assert_eq!(app.personas.len(), 2);
            assert_eq!(app.active_persona.display_name, "Work");
            assert_eq!(app.active_persona.avatar_glyph, "💼");
            assert_eq!(app.identity.bio, "Builder");
            assert!(
                !app.stack.is_empty() && app.stack[0].summary.contains("keep-me"),
                "Global Stack must be preserved after modal persona creation"
            );

            let saved_draft = app.node.active_persona_profile_draft();
            assert!(saved_draft.fields.iter().any(|f| {
                f.kind == ProfileFieldKind::Email
                    && f.value == "alice@work.example"
                    && f.publish_public
            }));
            assert!(
                !saved_draft.fields.iter().any(|f| f.value == "+1-555-0199"),
                "Unchecked Phone field must stay off Work's public profile stream"
            );

            // 3. Edit Public Profile pre-populates Work's saved email/bio and seals updates cleanly
            let _ = app.update(Message::OpenEditProfileModal);
            assert!(app.onboarding.profile_modal_open);
            assert_eq!(
                app.onboarding.profile_modal_mode,
                ProfileModalMode::EditActive
            );
            assert_eq!(app.onboarding.profile_display_name, "Work");
            assert_eq!(app.onboarding.profile_bio, "Builder");
            assert!(app.onboarding.profile_fields.iter().any(|f| {
                f.kind == ProfileFieldKind::Email
                    && f.value == "alice@work.example"
                    && f.publish_public
            }));
            let _ = app.view();

            let _ = app.update(Message::Onboarding(OnboardingAction::BioChanged(
                "Updated Bio".to_string(),
            )));
            let _ = app.update(Message::Onboarding(OnboardingAction::CompleteProfile));
            assert!(!app.onboarding.profile_modal_open);
            assert_eq!(app.identity.bio, "Updated Bio");
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn resolved_kcats_cache_dir_contains_complete_stdlib() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let dir = crate::platform::resolve_kcats_cache_dir();
        assert!(
            subverse_core::has_complete_kcats_stdlib_cache(&dir),
            "expected complete kcats stdlib cache at {}",
            dir.display()
        );
    }

    #[test]
    fn empty_list_ui_helpers_and_render_smoke() {
        assert!(is_empty_list_summary("List", "0 items"));
        assert!(is_empty_list_summary("List", "0 items (🔳)"));
        assert!(!is_empty_list_summary("List", "1 item"));
        assert!(!is_empty_list_summary("Set", "0 items"));
        assert!(!is_empty_list_summary("Text", "\"0 items\""));

        let mk_pill = |type_name: &str, summary: &str| StackPill {
            index: 0,
            type_name: type_name.to_string(),
            type_hue: 0,
            summary: summary.to_string(),
            is_container: true,
            is_append_only: false,
            can_send_to_weave: true,
        };
        let empty_pill = mk_pill("List", "0 items");
        assert!(is_empty_list_pill(&empty_pill));
        assert_eq!(pill_summary_label(&empty_pill), "🔳");
        assert_eq!(format_pill_colon_label(&empty_pill), "🔳");
        assert_eq!(format_pill_paren_label(&empty_pill), "🔳");

        let nonempty_list_pill = mk_pill("List", "2 items");
        assert!(!is_empty_list_pill(&nonempty_list_pill));
        assert_eq!(pill_summary_label(&nonempty_list_pill), "2 items");
        assert_eq!(format_pill_colon_label(&nonempty_list_pill), "List: 2 items");
        assert_eq!(
            format_pill_paren_label(&nonempty_list_pill),
            "List (2 items)"
        );

        let empty_set_pill = mk_pill("Set", "0 items");
        assert!(!is_empty_list_pill(&empty_set_pill));
        assert_eq!(pill_summary_label(&empty_set_pill), "0 items");
        assert_eq!(format_pill_colon_label(&empty_set_pill), "Set: 0 items");

        let mk_node = |kind: UiKind| subverse_core::UiNode {
            id: 0,
            kind,
            item_handle: None,
            item_id: None,
            responds_to: None,
            response_count: 0,
            cited_by_count: 0,
            on_stack: false,
            sealed_in_tos_stream: false,
            scope_rollup: None,
        };

        assert_eq!(
            scalar_preview(&mk_node(UiKind::DrilldownRef {
                type_name: "List".to_string(),
                type_hue: 0,
                summary: "0 items".to_string(),
                drill_kcats: None,
            })),
            Some("🔳".to_string())
        );
        assert_eq!(
            scalar_preview(&mk_node(UiKind::DrilldownRef {
                type_name: "List".to_string(),
                type_hue: 0,
                summary: "0 items (🔳)".to_string(),
                drill_kcats: None,
            })),
            Some("🔳".to_string())
        );
        assert_eq!(
            scalar_preview(&mk_node(UiKind::DrilldownRef {
                type_name: "List".to_string(),
                type_hue: 0,
                summary: "2 items".to_string(),
                drill_kcats: None,
            })),
            None
        );
        assert_eq!(
            scalar_preview(&mk_node(UiKind::CollectionView {
                default_mode: CollectionMode::List,
                supports_table: false,
                table_columns: Vec::new(),
                items: Vec::new(),
                is_set: false,
                truncated_count: 0,
            })),
            Some("🔳".to_string())
        );
        assert_eq!(
            scalar_preview(&mk_node(UiKind::CollectionView {
                default_mode: CollectionMode::List,
                supports_table: false,
                table_columns: Vec::new(),
                items: vec![1],
                is_set: false,
                truncated_count: 0,
            })),
            None
        );
        assert_eq!(
            scalar_preview(&mk_node(UiKind::CollectionView {
                default_mode: CollectionMode::List,
                supports_table: false,
                table_columns: Vec::new(),
                items: Vec::new(),
                is_set: true,
                truncated_count: 0,
            })),
            None
        );

        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_empty_list_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let _ = app.update(Message::RunWord("🔳".to_string()));
            let _ = app.update(Message::RunWord("[[a []] [b 🔳] [c [1 2]]]".to_string()));
            assert_eq!(app.stack.len(), 2);
            assert!(is_empty_list_pill(&app.stack[1]));

            let _ = app.update(Message::StackPillPressed(0));
            let _ = app.view();

            let _ = app.update(Message::StackPillPressed(1));
            let _ = app.view();
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn schema_sidebar_cards_and_quick_query_buttons_inspect_distinct_results() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_schemas_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            assert!(
                app.schemas.len() >= 2,
                "expected at least 2 loaded schemas, got {}",
                app.schemas.len()
            );

            let _ = app.update(Message::SelectSidebarTab(SidebarTab::Schemas));
            let _ = app.view();

            let first_name = app
                .schemas
                .iter()
                .find(|s| s.name == "Person")
                .map(|s| s.name.clone())
                .unwrap_or_else(|| app.schemas[0].name.clone());
            let second_name = app
                .schemas
                .iter()
                .find(|s| s.name == "Image" && s.name != first_name)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| {
                    app.schemas
                        .iter()
                        .find(|s| s.name != first_name)
                        .expect("second distinct schema")
                        .name
                        .clone()
                });

            let _ = app.update(Message::RunWord(schema_inspect_kcats(&first_name)));
            assert_eq!(app.last_error, None);
            assert_eq!(app.stack.len(), 1);
            assert_eq!(app.stack[0].type_name, "NodeType");
            assert_eq!(app.stack[0].summary, first_name);
            let tree1 = app
                .inspected_tree
                .as_ref()
                .expect("first schema inspected_tree");
            match &tree1.nodes[tree1.root as usize].kind {
                subverse_core::UiKind::KeyValueCard {
                    type_label,
                    subtitle,
                    rows,
                    ..
                } => {
                    assert_eq!(type_label, "NodeType");
                    assert_eq!(subtitle.as_deref(), Some(first_name.as_str()));
                    assert!(!rows.is_empty(), "NodeType card should display schema fields");
                }
                other => panic!("expected KeyValueCard for first schema, got {other:?}"),
            }

            let _ = app.update(Message::RunWord(schema_inspect_kcats(&second_name)));
            assert_eq!(app.last_error, None);
            assert_eq!(app.stack.len(), 2);
            assert_eq!(app.stack[0].type_name, "NodeType");
            assert_eq!(app.stack[0].summary, second_name);
            let tree2 = app
                .inspected_tree
                .as_ref()
                .expect("second schema inspected_tree");
            match &tree2.nodes[tree2.root as usize].kind {
                subverse_core::UiKind::KeyValueCard {
                    type_label,
                    subtitle,
                    rows,
                    ..
                } => {
                    assert_eq!(type_label, "NodeType");
                    assert_eq!(subtitle.as_deref(), Some(second_name.as_str()));
                    assert!(!rows.is_empty(), "NodeType card should display schema fields");
                }
                other => panic!("expected KeyValueCard for second schema, got {other:?}"),
            }

            let _ = app.update(Message::RunWord(KC_QUERY_SCHEMAS.to_string()));
            assert_eq!(app.last_error, None);
            assert_eq!(app.stack.len(), 3);
            let schemas_tree = app
                .inspected_tree
                .as_ref()
                .expect("schemas query inspected_tree");
            match &schemas_tree.nodes[schemas_tree.root as usize].kind {
                subverse_core::UiKind::CollectionView { items, .. } => {
                    assert_eq!(items.len(), app.schemas.len());
                }
                other => panic!("expected CollectionView for KC_QUERY_SCHEMAS, got {other:?}"),
            }

            let _ = app.update(Message::RunWord(KC_QUERY_PHOTOS.to_string()));
            assert_eq!(app.last_error, None);
            assert_eq!(app.stack.len(), 4);
            let photos_tree = app
                .inspected_tree
                .as_ref()
                .expect("photos query inspected_tree");
            assert!(matches!(
                photos_tree.nodes[photos_tree.root as usize].kind,
                subverse_core::UiKind::CollectionView { .. }
            ));

            let _ = app.update(Message::RunWord(KC_INSPECT_IDENTITY.to_string()));
            assert_eq!(app.last_error, None);
            assert_eq!(app.stack.len(), 5);
            assert_eq!(app.stack[0].type_name, "SubverseIdentity");
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    mod selectable_text_harness {
        use crate::selectable_text::{
            extract_selection_text, word_bounds_at, SelectableRich, SelectableText,
        };
        use iced::advanced::clipboard::{self, Clipboard};
        use iced::advanced::graphics::text::Paragraph as GraphicsParagraph;
        use iced::advanced::layout::{self, Layout};
        use iced::advanced::renderer::{self, Quad};
        use iced::advanced::text::{self, LineHeight, Paragraph as _, Shaping, Span, Wrapping};
        use iced::advanced::widget::{tree::Tree, Operation, Widget};
        use iced::advanced::{mouse, Shell};
        use iced::event::{self, Event};
        use iced::keyboard::{self, key, Modifiers};
        use iced::{
            alignment, Background, Color, Font, Length, Pixels, Point, Rectangle, Size,
            Transformation,
        };

        #[derive(Default)]
        struct RecordingClipboard {
            standard: Option<String>,
            primary: Option<String>,
        }

        impl Clipboard for RecordingClipboard {
            fn read(&self, kind: clipboard::Kind) -> Option<String> {
                match kind {
                    clipboard::Kind::Standard => self.standard.clone(),
                    clipboard::Kind::Primary => self.primary.clone(),
                }
            }

            fn write(&mut self, kind: clipboard::Kind, contents: String) {
                match kind {
                    clipboard::Kind::Standard => self.standard = Some(contents),
                    clipboard::Kind::Primary => self.primary = Some(contents),
                }
            }
        }

        #[derive(Default)]
        struct MockTextRenderer;

        impl renderer::Renderer for MockTextRenderer {
            fn start_layer(&mut self, _bounds: Rectangle) {}
            fn end_layer(&mut self) {}
            fn start_transformation(&mut self, _transformation: Transformation) {}
            fn end_transformation(&mut self) {}
            fn fill_quad(&mut self, _quad: Quad, _background: impl Into<Background>) {}
            fn clear(&mut self) {}
        }

        impl text::Renderer for MockTextRenderer {
            type Font = Font;
            type Paragraph = GraphicsParagraph;
            type Editor = iced::advanced::graphics::text::Editor;

            const ICON_FONT: Self::Font = Font::DEFAULT;
            const CHECKMARK_ICON: char = '✓';
            const ARROW_DOWN_ICON: char = '▼';

            fn default_font(&self) -> Self::Font {
                Font::DEFAULT
            }

            fn default_size(&self) -> Pixels {
                Pixels(14.0)
            }

            fn fill_paragraph(
                &mut self,
                _text: &Self::Paragraph,
                _position: Point,
                _color: Color,
                _clip_bounds: Rectangle,
            ) {
            }

            fn fill_editor(
                &mut self,
                _editor: &Self::Editor,
                _position: Point,
                _color: Color,
                _clip_bounds: Rectangle,
            ) {
            }

            fn fill_text(
                &mut self,
                _text: text::Text<String, Self::Font>,
                _position: Point,
                _color: Color,
                _clip_bounds: Rectangle,
            ) {
            }
        }

        fn measure_width(s: &str, size: f32) -> f32 {
            let p = GraphicsParagraph::with_text(text::Text {
                content: s,
                bounds: Size::new(1000.0, 100.0),
                size: Pixels(size),
                line_height: LineHeight::default(),
                font: Font::DEFAULT,
                horizontal_alignment: alignment::Horizontal::Left,
                vertical_alignment: alignment::Vertical::Top,
                shaping: Shaping::Advanced,
                wrapping: Wrapping::None,
            });
            p.min_bounds().width
        }

        fn key_cmd(ch: &'static str) -> Event {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Character(ch.into()),
                modified_key: keyboard::Key::Character(ch.into()),
                physical_key: key::Physical::Unidentified(key::NativeCode::Unidentified),
                location: keyboard::Location::Standard,
                modifiers: Modifiers::CTRL,
                text: None,
            })
        }

        fn dispatch<Msg, W>(
            w: &mut W,
            tree: &mut Tree,
            node: &layout::Node,
            event: Event,
            cursor: mouse::Cursor,
            clipboard: &mut dyn Clipboard,
            messages: &mut Vec<Msg>,
        ) -> event::Status
        where
            W: Widget<Msg, iced::Theme, MockTextRenderer>,
        {
            let renderer = MockTextRenderer;
            let mut shell = Shell::new(messages);
            let viewport = Rectangle::with_size(Size::new(800.0, 600.0));
            w.on_event(
                tree,
                event,
                Layout::new(node),
                cursor,
                &renderer,
                clipboard,
                &mut shell,
                &viewport,
            )
        }

        fn layout_plain<'a>(
            w: &SelectableText<'a, iced::Theme, MockTextRenderer>,
            tree: &mut Tree,
        ) -> layout::Node {
            let renderer = MockTextRenderer;
            Widget::<(), iced::Theme, MockTextRenderer>::layout(
                w,
                tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(400.0, 200.0)),
            )
        }

        fn left_click_at<Msg, W>(
            w: &mut W,
            tree: &mut Tree,
            node: &layout::Node,
            pos: Point,
            cb: &mut RecordingClipboard,
            msgs: &mut Vec<Msg>,
        ) where
            W: Widget<Msg, iced::Theme, MockTextRenderer>,
        {
            dispatch(
                w,
                tree,
                node,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                mouse::Cursor::Available(pos),
                cb,
                msgs,
            );
            dispatch(
                w,
                tree,
                node,
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                mouse::Cursor::Available(pos),
                cb,
                msgs,
            );
        }

        #[test]
        fn selectable_text_drag_copy_primary_and_utf8_emoji() {
            assert_eq!(word_bounds_at("graph-query 🚀 café", 5), (0, 11));
            assert_eq!(word_bounds_at("graph-query 🚀 café", 17), (17, 22));

            let content = "Hello 🚀 café world";
            let mut widget = SelectableText::<iced::Theme, MockTextRenderer>::new(content)
                .size(16)
                .width(Length::Fixed(400.0));
            let mut tree = Tree::new(&widget as &dyn Widget<(), iced::Theme, MockTextRenderer>);
            let node = layout_plain(&widget, &mut tree);
            let b = node.bounds();
            let mid_y = b.y + b.height / 2.0;

            let mut cb = RecordingClipboard::default();
            let mut msgs = Vec::<()>::new();

            let p0 = Point::new(b.x + 1.0, mid_y);
            let p1 = Point::new(b.x + b.width - 1.0, mid_y);

            assert_eq!(
                dispatch(
                    &mut widget,
                    &mut tree,
                    &node,
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    mouse::Cursor::Available(p0),
                    &mut cb,
                    &mut msgs,
                ),
                event::Status::Captured
            );
            assert_eq!(
                dispatch(
                    &mut widget,
                    &mut tree,
                    &node,
                    Event::Mouse(mouse::Event::CursorMoved { position: p1 }),
                    mouse::Cursor::Available(p1),
                    &mut cb,
                    &mut msgs,
                ),
                event::Status::Captured
            );
            assert_eq!(
                dispatch(
                    &mut widget,
                    &mut tree,
                    &node,
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                    mouse::Cursor::Available(p1),
                    &mut cb,
                    &mut msgs,
                ),
                event::Status::Captured
            );

            let primary = cb.primary.clone().expect("primary clipboard after drag");
            assert!(
                primary.starts_with("Hello") && primary.contains("🚀") && primary.contains("café"),
                "expected multi-byte/emoji substring, got {primary:?}"
            );

            assert_eq!(
                dispatch(
                    &mut widget,
                    &mut tree,
                    &node,
                    key_cmd("c"),
                    mouse::Cursor::Available(p1),
                    &mut cb,
                    &mut msgs,
                ),
                event::Status::Captured
            );
            assert_eq!(cb.standard.as_deref(), Some(primary.as_str()));

            let p = GraphicsParagraph::with_text(text::Text {
                content,
                bounds: Size::new(400.0, 200.0),
                size: Pixels(16.0),
                line_height: LineHeight::default(),
                font: Font::DEFAULT,
                horizontal_alignment: alignment::Horizontal::Left,
                vertical_alignment: alignment::Vertical::Top,
                shaping: Shaping::Advanced,
                wrapping: Wrapping::Word,
            });
            let extracted = extract_selection_text(
                p.buffer(),
                Some((
                    iced::advanced::graphics::text::cosmic_text::Cursor::new(0, 7),
                    iced::advanced::graphics::text::cosmic_text::Cursor::new(0, 15),
                )),
            );
            assert!(extracted.is_some());
        }

        #[test]
        fn selectable_text_double_triple_ctrl_a_outside_clear_and_focus_descendant() {
            let content = "alpha graph-query beta\nsecond line";
            let mut widget = SelectableText::<iced::Theme, MockTextRenderer>::new(content)
                .size(16)
                .width(Length::Fixed(400.0));
            let mut tree = Tree::new(&widget as &dyn Widget<(), iced::Theme, MockTextRenderer>);
            let node = layout_plain(&widget, &mut tree);
            let b = node.bounds();

            let w_before = measure_width("alpha ", 16.0);
            let w_after = measure_width("alpha graph-query", 16.0);
            let word_pt = Point::new(b.x + (w_before + w_after) / 2.0, b.y + 8.0);

            let mut cb = RecordingClipboard::default();
            let mut msgs = Vec::<()>::new();

            // Double-click selects hyphenated word `graph-query`.
            left_click_at(&mut widget, &mut tree, &node, word_pt, &mut cb, &mut msgs);
            left_click_at(&mut widget, &mut tree, &node, word_pt, &mut cb, &mut msgs);
            assert_eq!(cb.primary.as_deref(), Some("graph-query"));

            // Triple-click selects entire first line.
            left_click_at(&mut widget, &mut tree, &node, word_pt, &mut cb, &mut msgs);
            assert_eq!(cb.primary.as_deref(), Some("alpha graph-query beta"));

            // Ctrl+A selects all lines.
            assert_eq!(
                dispatch(
                    &mut widget,
                    &mut tree,
                    &node,
                    key_cmd("a"),
                    mouse::Cursor::Available(word_pt),
                    &mut cb,
                    &mut msgs,
                ),
                event::Status::Captured
            );
            assert_eq!(cb.primary.as_deref(), Some(content));

            // Left-click outside clears selection/focus and returns Ignored.
            let outside_pt = Point::new(b.x + b.width + 40.0, b.y + 8.0);
            assert_eq!(
                dispatch(
                    &mut widget,
                    &mut tree,
                    &node,
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                    mouse::Cursor::Available(outside_pt),
                    &mut cb,
                    &mut msgs,
                ),
                event::Status::Ignored
            );
            cb.standard = None;
            assert_eq!(
                dispatch(
                    &mut widget,
                    &mut tree,
                    &node,
                    key_cmd("c"),
                    mouse::Cursor::Available(outside_pt),
                    &mut cb,
                    &mut msgs,
                ),
                event::Status::Ignored
            );
            assert_eq!(cb.standard, None);

            // Outside right-click also clears selection/focus and returns Ignored.
            left_click_at(&mut widget, &mut tree, &node, word_pt, &mut cb, &mut msgs);
            dispatch(
                &mut widget,
                &mut tree,
                &node,
                key_cmd("a"),
                mouse::Cursor::Available(word_pt),
                &mut cb,
                &mut msgs,
            );
            assert_eq!(
                dispatch(
                    &mut widget,
                    &mut tree,
                    &node,
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
                    mouse::Cursor::Available(outside_pt),
                    &mut cb,
                    &mut msgs,
                ),
                event::Status::Ignored
            );
            assert_eq!(
                dispatch(
                    &mut widget,
                    &mut tree,
                    &node,
                    key_cmd("c"),
                    mouse::Cursor::Available(outside_pt),
                    &mut cb,
                    &mut msgs,
                ),
                event::Status::Ignored
            );
            assert_eq!(cb.standard, None);

            // FocusDescendant targeting workbench editor unfocuses/clears outside SelectableText.
            left_click_at(&mut widget, &mut tree, &node, word_pt, &mut cb, &mut msgs);
            dispatch(
                &mut widget,
                &mut tree,
                &node,
                key_cmd("a"),
                mouse::Cursor::Available(word_pt),
                &mut cb,
                &mut msgs,
            );
            let mut focus_op = crate::tooltips::FocusDescendant::new(
                crate::tooltips::workbench_editor_container_id().into(),
            );
            let other_id: iced::advanced::widget::Id =
                iced::advanced::widget::Id::new("other_widget");
            let renderer = MockTextRenderer;
            <crate::tooltips::FocusDescendant as Operation<()>>::container(
                &mut focus_op,
                Some(&other_id),
                b,
                &mut |op| {
                    Widget::<(), iced::Theme, MockTextRenderer>::operate(
                        &widget,
                        &mut tree,
                        Layout::new(&node),
                        &renderer,
                        op,
                    );
                },
            );
            assert_eq!(
                dispatch(
                    &mut widget,
                    &mut tree,
                    &node,
                    key_cmd("c"),
                    mouse::Cursor::Available(word_pt),
                    &mut cb,
                    &mut msgs,
                ),
                event::Status::Ignored
            );
            assert_eq!(cb.standard, None);
        }

        #[test]
        fn selectable_rich_link_click_vs_drag() {
            let spans = [
                Span::new("see "),
                Span::new("citation").link("cit-1".to_string()),
                Span::new(" tail"),
            ];
            let mut widget =
                SelectableRich::<String, iced::Theme, MockTextRenderer>::with_spans(spans)
                    .size(16)
                    .width(Length::Fixed(400.0));
            let mut tree =
                Tree::new(&widget as &dyn Widget<String, iced::Theme, MockTextRenderer>);
            let renderer = MockTextRenderer;
            let node = widget.layout(
                &mut tree,
                &renderer,
                &layout::Limits::new(Size::ZERO, Size::new(400.0, 200.0)),
            );
            let b = node.bounds();

            let w_see = measure_width("see ", 16.0);
            let w_cit = measure_width("see citation", 16.0);
            let cit_mid = Point::new(b.x + (w_see + w_cit) / 2.0, b.y + b.height / 2.0);
            let near_pt = Point::new(cit_mid.x + 2.0, cit_mid.y);

            let mut cb = RecordingClipboard::default();
            let mut msgs = Vec::<String>::new();

            // Click within <= 3px deadband publishes link message.
            dispatch(
                &mut widget,
                &mut tree,
                &node,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                mouse::Cursor::Available(cit_mid),
                &mut cb,
                &mut msgs,
            );
            dispatch(
                &mut widget,
                &mut tree,
                &node,
                Event::Mouse(mouse::Event::CursorMoved { position: near_pt }),
                mouse::Cursor::Available(near_pt),
                &mut cb,
                &mut msgs,
            );
            dispatch(
                &mut widget,
                &mut tree,
                &node,
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                mouse::Cursor::Available(near_pt),
                &mut cb,
                &mut msgs,
            );
            assert_eq!(msgs, vec!["cit-1".to_string()]);

            // Drag > 3px selects text into Primary clipboard and suppresses link activation.
            msgs.clear();
            cb.primary = None;
            let drag_end = Point::new(cit_mid.x + 30.0, cit_mid.y);
            dispatch(
                &mut widget,
                &mut tree,
                &node,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                mouse::Cursor::Available(cit_mid),
                &mut cb,
                &mut msgs,
            );
            dispatch(
                &mut widget,
                &mut tree,
                &node,
                Event::Mouse(mouse::Event::CursorMoved { position: drag_end }),
                mouse::Cursor::Available(drag_end),
                &mut cb,
                &mut msgs,
            );
            dispatch(
                &mut widget,
                &mut tree,
                &node,
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)),
                mouse::Cursor::Available(drag_end),
                &mut cb,
                &mut msgs,
            );
            assert!(msgs.is_empty(), "drag > 3px must not trigger link click");
            assert!(
                cb.primary.is_some(),
                "drag > 3px should populate Primary clipboard"
            );
        }

        #[test]
        fn selectable_text_and_rich_clear_selection_on_content_change() {
            let renderer = MockTextRenderer;
            let limits = layout::Limits::new(Size::ZERO, Size::new(400.0, 200.0));
            let mut cb = RecordingClipboard::default();
            let mut msgs = Vec::<()>::new();

            let mut w1 = SelectableText::<iced::Theme, MockTextRenderer>::new("first content")
                .size(16)
                .width(Length::Fixed(400.0));
            let mut t1 = Tree::new(&w1 as &dyn Widget<(), iced::Theme, MockTextRenderer>);
            let n1 = layout_plain(&w1, &mut t1);
            let b1 = n1.bounds();
            let pt1 = Point::new(b1.x + 8.0, b1.y + 8.0);
            left_click_at(&mut w1, &mut t1, &n1, pt1, &mut cb, &mut msgs);
            dispatch(
                &mut w1,
                &mut t1,
                &n1,
                key_cmd("a"),
                mouse::Cursor::Available(pt1),
                &mut cb,
                &mut msgs,
            );
            assert_eq!(
                dispatch(
                    &mut w1,
                    &mut t1,
                    &n1,
                    key_cmd("c"),
                    mouse::Cursor::Available(pt1),
                    &mut cb,
                    &mut msgs,
                ),
                event::Status::Captured
            );
            assert_eq!(cb.standard.as_deref(), Some("first content"));

            let w2 = SelectableText::<iced::Theme, MockTextRenderer>::new("replaced content")
                .size(16)
                .width(Length::Fixed(400.0));
            let mut w2_mut = w2;
            let n2 = layout_plain(&w2_mut, &mut t1);
            cb.standard = None;
            assert_eq!(
                dispatch(
                    &mut w2_mut,
                    &mut t1,
                    &n2,
                    key_cmd("c"),
                    mouse::Cursor::Available(pt1),
                    &mut cb,
                    &mut msgs,
                ),
                event::Status::Ignored
            );
            assert_eq!(cb.standard, None);

            let mut rich_msgs = Vec::<String>::new();
            let spans1 = [Span::new("alpha")];
            let mut rw1 =
                SelectableRich::<String, iced::Theme, MockTextRenderer>::with_spans(spans1)
                    .size(16)
                    .width(Length::Fixed(400.0));
            let mut rt =
                Tree::new(&rw1 as &dyn Widget<String, iced::Theme, MockTextRenderer>);
            let rn1 = rw1.layout(&mut rt, &renderer, &limits);
            left_click_at(&mut rw1, &mut rt, &rn1, pt1, &mut cb, &mut rich_msgs);
            dispatch(
                &mut rw1,
                &mut rt,
                &rn1,
                key_cmd("a"),
                mouse::Cursor::Available(pt1),
                &mut cb,
                &mut rich_msgs,
            );
            assert_eq!(cb.primary.as_deref(), Some("alpha"));

            let spans2 = [Span::new("beta")];
            let mut rw2 =
                SelectableRich::<String, iced::Theme, MockTextRenderer>::with_spans(spans2)
                    .size(16)
                    .width(Length::Fixed(400.0));
            let rn2 = rw2.layout(&mut rt, &renderer, &limits);
            cb.standard = None;
            assert_eq!(
                dispatch(
                    &mut rw2,
                    &mut rt,
                    &rn2,
                    key_cmd("c"),
                    mouse::Cursor::Available(pt1),
                    &mut cb,
                    &mut rich_msgs,
                ),
                event::Status::Ignored
            );
            assert_eq!(cb.standard, None);
        }

        #[test]
        fn selectable_text_context_menu_overlay_copy_and_select_all() {
            let content = "line one\nline two";
            let mut widget = SelectableText::<iced::Theme, MockTextRenderer>::new(content)
                .size(16)
                .width(Length::Fixed(400.0));
            let mut tree = Tree::new(&widget as &dyn Widget<(), iced::Theme, MockTextRenderer>);
            let renderer = MockTextRenderer;
            let node = layout_plain(&widget, &mut tree);
            let b = node.bounds();
            let click_pt = Point::new(b.x + 12.0, b.y + 8.0);
            let mut cb = RecordingClipboard::default();
            let mut msgs = Vec::<()>::new();

            // First right-click (no selection): overlay shows only "Select All" at index 0.
            assert_eq!(
                dispatch(
                    &mut widget,
                    &mut tree,
                    &node,
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
                    mouse::Cursor::Available(click_pt),
                    &mut cb,
                    &mut msgs,
                ),
                event::Status::Captured
            );
            {
                let mut ov = widget
                    .overlay(
                        &mut tree,
                        Layout::new(&node),
                        &renderer,
                        iced::Vector::ZERO,
                    )
                    .expect("context menu overlay");
                let ov_node = ov.layout(&renderer, Size::new(500.0, 500.0));
                let item0 = ov_node.bounds().center();
                let mut shell = Shell::new(&mut msgs);
                assert_eq!(
                    ov.on_event(
                        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                        Layout::new(&ov_node),
                        mouse::Cursor::Available(item0),
                        &renderer,
                        &mut cb,
                        &mut shell,
                    ),
                    event::Status::Captured
                );
            }
            assert!(cb.primary.as_deref() == Some(content));
            assert!(Widget::<(), iced::Theme, MockTextRenderer>::overlay(
                &mut widget,
                &mut tree,
                Layout::new(&node),
                &renderer,
                iced::Vector::ZERO
            )
            .is_none());

            // Second right-click (with active selection): index 0 is now "Copy".
            assert_eq!(
                dispatch(
                    &mut widget,
                    &mut tree,
                    &node,
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
                    mouse::Cursor::Available(click_pt),
                    &mut cb,
                    &mut msgs,
                ),
                event::Status::Captured
            );
            cb.standard = None;
            cb.primary = None;
            {
                let mut ov = widget
                    .overlay(
                        &mut tree,
                        Layout::new(&node),
                        &renderer,
                        iced::Vector::ZERO,
                    )
                    .expect("context menu overlay with Copy");
                let ov_node = ov.layout(&renderer, Size::new(500.0, 500.0));
                let ob = ov_node.bounds();
                let copy_pt = Point::new(ob.center_x(), ob.y + 18.0);
                let mut shell = Shell::new(&mut msgs);
                assert_eq!(
                    ov.on_event(
                        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)),
                        Layout::new(&ov_node),
                        mouse::Cursor::Available(copy_pt),
                        &renderer,
                        &mut cb,
                        &mut shell,
                    ),
                    event::Status::Captured
                );
            }
            assert_eq!(cb.standard.as_deref(), Some(content));
            assert!(cb.primary.as_deref() == Some(content));
            assert!(Widget::<(), iced::Theme, MockTextRenderer>::overlay(
                &mut widget,
                &mut tree,
                Layout::new(&node),
                &renderer,
                iced::Vector::ZERO
            )
            .is_none());
        }

        #[test]
        fn scope_nav_bar_hidden_for_flat_weave_and_shown_when_zoomed() {
            let empty_tree = subverse_core::UiTree {
                root: 0,
                nodes: vec![],
            };
            let mk_item = |id: &str| subverse_core::WeaveItem {
                id: id.to_string(),
                content: empty_tree.clone(),
            };

            // Flat weave with multiple items (e.g. kcats tutorial): no other level -> hidden
            let flat_multi = subverse_core::WeaveScopeView {
                weave_id: "weave_kcats_tutorial".to_string(),
                focus_id: None,
                breadcrumbs: vec![],
                focused_header: None,
                branch_on_input: false,
                active_mode: subverse_core::CollectionMode::List,
                supports_table: false,
                table_columns: vec![],
                items: vec![mk_item("a"), mk_item("b"), mk_item("c")],
                collection_tree: None,
            };
            assert!(!crate::views_workspace::should_show_scope_nav_bar(&flat_multi));

            // Zoomed into a sub-level -> shown
            let zoomed = subverse_core::WeaveScopeView {
                focus_id: Some("thread-1".to_string()),
                breadcrumbs: vec![subverse_core::ScopeCrumb {
                    item_id: "thread-1".to_string(),
                    title: "Thread 1".to_string(),
                }],
                ..flat_multi.clone()
            };
            assert!(crate::views_workspace::should_show_scope_nav_bar(&zoomed));

            // Branching scope -> shown
            let branching = subverse_core::WeaveScopeView {
                branch_on_input: true,
                ..flat_multi
            };
            assert!(crate::views_workspace::should_show_scope_nav_bar(&branching));
        }

        #[test]
        fn map_card_renders_custom_icons_and_opens_place_document_reader() {
            use super::*;
            let _env_guard = TEST_ENV_LOCK.lock().unwrap();
            let ns = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_map_test_{ns}"));
            std::fs::create_dir_all(&tmp_dir).unwrap();
            std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

            let rt = tokio::runtime::Runtime::new().unwrap();
            rt.block_on(async {
                let (mut app, _task) = SubverseDesktop::boot();
                let eval_out = app.node.eval_kcats(
                    "workspace".to_string(),
                    r##"[[[type Location] [id "shrine_meiji"] [name "Meiji Jingu"] [icon "⛩️"] [lat 35.6764] [lon 139.6993] [description "# Meiji Shrine\n\nForested Shinto shrine in Shibuya."]]
                         [[type FlightStatus] [id "flight_nh108"] [flight_iata "NH108"] [route "HND -> SFO"] [lat 35.5494] [lon 139.7798] [heading_deg 62.0]]] map-card"##.to_string(),
                );
                assert!(eval_out.ok, "map-card eval failed: {:?}", eval_out.error_message);
                let _ = app.update(Message::NodeEvent(NodeEvent::StackChanged { depth: 1 }));

                let tree = app.inspected_tree.clone().expect("inspected Map tree");
                let root = &tree.nodes[tree.root as usize];
                let (map_id, doc_handle, doc_id) = match &root.kind {
                    UiKind::Map {
                        map_id,
                        markers,
                        ..
                    } => {
                        assert_eq!(markers.len(), 2);
                        assert_eq!(markers[0].icon, "⛩️");
                        assert_eq!(markers[0].title, "Meiji Jingu");
                        assert_eq!(markers[1].icon, "✈️");
                        assert_eq!(markers[1].heading_deg, Some(62.0));
                        let d_idx = markers[0].doc_node.expect("synthesized place Document") as usize;
                        let dn = &tree.nodes[d_idx];
                        let did = match &dn.kind {
                            UiKind::Document { doc_id, raw_markdown, .. } => {
                                assert!(raw_markdown.contains("Forested Shinto shrine"));
                                doc_id.clone()
                            }
                            other => panic!("expected UiKind::Document, got {other:?}"),
                        };
                        (map_id.clone(), dn.item_handle.clone(), did)
                    }
                    other => panic!("expected UiKind::Map, got {other:?}"),
                };

                // Render initial map card, select marker (Place Card overlay), zoom, fit, expand fullscreen, and open DocumentReader
                let _ = app.view();
                let _ = app.update(Message::UiTreeAction(UiAction::Map(
                    crate::map_widget::MapUiAction::SelectMarker {
                        map_id: map_id.clone(),
                        marker_id: Some("shrine_meiji".to_string()),
                    },
                )));
                assert!(
                    !app.map_states[&map_id].user_moved_camera,
                    "selecting a marker must not freeze live camera auto-follow"
                );
                let _ = app.view();
                let _ = app.update(Message::UiTreeAction(UiAction::Map(
                    crate::map_widget::MapUiAction::SetCamera {
                        map_id: map_id.clone(),
                        center_lat: 35.6764,
                        center_lon: 139.6993,
                        zoom: 14.0,
                        width_px: 640,
                        height_px: 320,
                    },
                )));
                assert!(
                    app.map_states[&map_id].user_moved_camera,
                    "manual SetCamera must mark user_moved_camera = true"
                );
                let _ = app.view();

                let _ = app.update(Message::UiTreeAction(UiAction::Map(
                    crate::map_widget::MapUiAction::FitBounds {
                        map_id: map_id.clone(),
                        center_lat: 35.61,
                        center_lon: 139.74,
                        zoom: 11.0,
                        width_px: 640,
                        height_px: 320,
                    },
                )));
                assert!(
                    !app.map_states[&map_id].user_moved_camera,
                    "FitBounds must re-enable live camera auto-follow"
                );

                // Expand fullscreen map modal, open DocumentReader on top, then dismiss via Esc ladder
                let _ = app.update(Message::UiTreeAction(UiAction::Map(
                    crate::map_widget::MapUiAction::ToggleExpand {
                        map_id: Some(map_id.clone()),
                    },
                )));
                assert_eq!(app.expanded_map_id.as_deref(), Some(map_id.as_str()));
                let _ = app.view();

                let _ = app.update(Message::UiTreeAction(UiAction::OpenDocumentReader {
                    item_handle: doc_handle,
                    doc_id,
                }));
                assert!(app.doc_reader.is_some(), "clicking marker Details must open DocumentReader");
                let _ = app.view();

                let _ = app.update(Message::CloseLightbox);
                assert!(
                    app.doc_reader.is_none() && app.expanded_map_id.is_some(),
                    "first Esc must dismiss DocumentReader while keeping expanded map open"
                );
                let _ = app.update(Message::CloseLightbox);
                assert!(
                    app.expanded_map_id.is_none(),
                    "second Esc must dismiss expanded map modal"
                );
                let _ = app.view();
            });

            let _ = std::fs::remove_dir_all(&tmp_dir);
        }
    }

    #[test]
    fn async_repl_location_prompts_modal_without_blocking_ui_thread() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_loc_async_{ns}"));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            // Verify empty code returns Task::none() without setting eval_in_flight
            let _ = app.eval_code_async("   ".to_string());
            assert!(!app.eval_in_flight);

            // 1. Mode 1: prompt over `location_prompt_tx`, verify non-blocking UI update + Deny
            app.host.set_test_location_mode(1);
            let eval_fut = app
                .begin_eval_code_async("location".to_string())
                .expect("eval future started");
            assert!(
                app.eval_in_flight,
                "begin_eval_code_async must return immediately on the UI thread with eval_in_flight = true"
            );
            // Duplicate async submission while in-flight is ignored safely
            let _ = app.eval_code_async("1 2 +".to_string());
            let _ = app.view();

            let eval_join = tokio::spawn(eval_fut);
            let reply_tx = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                app.location_prompt_rx.recv_async(),
            )
            .await
            .expect("prompt arrived before timeout")
            .expect("location_prompt_rx open");

            let _ = app.update(Message::LocationPermissionRequested(reply_tx));
            assert!(
                app.location_permission_prompt.is_some(),
                "LocationPermissionRequested must open the Desktop permission modal"
            );
            let _ = app.view();

            let _ = app.update(Message::AnswerLocationPermission(
                crate::platform::DesktopLocationDecision::Deny,
            ));
            assert!(app.location_permission_prompt.is_none());

            let finished_msg = tokio::time::timeout(std::time::Duration::from_secs(3), eval_join)
                .await
                .expect("Deny must unblock background eval immediately")
                .expect("eval join ok");
            let _ = app.update(finished_msg);
            assert!(!app.eval_in_flight);
            assert!(
                app.last_error
                    .as_deref()
                    .unwrap_or("")
                    .contains("Location permission denied or OS location services unavailable"),
                "expected clean error banner on Deny, got {:?}",
                app.last_error
            );
            let _ = app.update(Message::DismissError);
            assert!(app.stack.is_empty());

            // 2. Mode 2: prompt over `location_prompt_tx`, click AllowSession, and receive Location on ToS!
            app.host.set_test_location_mode(2);
            let eval_fut2 = app
                .begin_eval_code_async("location".to_string())
                .expect("second eval future started");
            assert!(app.eval_in_flight);
            let eval_join2 = tokio::spawn(eval_fut2);

            let reply_tx2 = tokio::time::timeout(
                std::time::Duration::from_secs(3),
                app.location_prompt_rx.recv_async(),
            )
            .await
            .expect("second prompt arrived")
            .expect("location_prompt_rx open");

            let _ = app.update(Message::LocationPermissionRequested(reply_tx2));
            let _ = app.update(Message::AnswerLocationPermission(
                crate::platform::DesktopLocationDecision::AllowSession,
            ));

            let finished_msg2 = tokio::time::timeout(std::time::Duration::from_secs(3), eval_join2)
                .await
                .expect("AllowSession must resolve `location` promptly")
                .expect("eval 2 join ok");
            let _ = app.update(finished_msg2);
            assert!(!app.eval_in_flight);
            assert_eq!(app.last_error, None);
            assert_eq!(app.stack.len(), 1);
            assert_eq!(app.stack[0].type_name, "Location");
            let _ = app.view();
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
