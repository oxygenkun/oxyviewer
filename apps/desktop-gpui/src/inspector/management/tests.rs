use super::*;
use crate::app::profile::Profile;
use std::time::Duration;

#[cfg(feature = "quality-check")]
#[test]
fn selection_precedes_a_backlog_of_marks_and_tags() {
    use crate::app::services::Services;
    use gpui::AppContext;
    use std::time::Instant;

    const COUNT: usize = 4096;
    let profile = Profile::new(true).unwrap();
    let (app, events) = OxyApp::open(profile.paths()).unwrap();
    let app = Arc::new(app);
    let services = Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
    let inbox = services.inbox.clone();
    let wake = services.changes.clone();
    let path = |i: usize| PathBuf::from(format!("photo-{i:04}.jpg"));
    let cx = gpui::TestAppContext::single();
    let model = cx.update(|cx| {
        cx.new(|cx| {
            let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
            view.session.add((0..COUNT).map(path).collect());
            view.session.selected = Some(COUNT - 1);
            view.session.filters.minimum = 3;
            view.session.filter(String::new());
            view.grid.shown = false;
            view.zoom = true;
            view
        })
    });
    let rate = |i, state_revision, rating| {
        inbox.projection(
            MetadataProjection {
                path: path(i),
                source_revision: "source".into(),
                state_revision,
                valid_at: 1,
                status: ResourceLoadStatus::Ready,
                rating: Some(rating),
                color_label: None,
                pick_label: None,
                error: None,
            },
            None,
        );
    };
    for i in 0..COUNT {
        rate(i, 2, 4);
        inbox.tags_changed(path(i), None);
    }
    let drain = || {
        wake.try_recv().unwrap();
        cx.update(|cx| model.update(cx, Viewer::apply_changes));
    };
    let start = Instant::now();
    drain();
    let first = start.elapsed();
    let merged = cx.read(|cx| {
        let view = model.read(cx);
        assert_eq!(view.session.marks[COUNT - 1].rating, 4);
        assert!(view.management.dirty.contains(&(COUNT - 1)));
        view.session.visible.len()
    });
    println!("first={merged} elapsed_us={}", first.as_micros());
    assert_eq!(merged, MARK_BATCH);
    assert_eq!(wake.len(), 1);
    // Selection and revisions can change before the next turn.
    cx.update(|cx| model.update(cx, |v, _| v.session.selected = Some(COUNT - 2)));
    rate(COUNT - 2, 4, 1);
    rate(COUNT - 2, 3, 5);
    drain();
    cx.read(|cx| {
        let view = model.read(cx);
        assert_eq!(view.session.marks[COUNT - 2].revision, 4);
        assert!(view.management.dirty.contains(&(COUNT - 2)));
        assert_eq!(view.management.dirty.len(), MARK_BATCH * 2);
    });
    // Replace both delivered and still pending marks. An unchanged rating
    // must advance the revision too, even without a visible row update.
    let latest = |i: usize| {
        let rating = if i == COUNT - 2 { 1 } else { 3 + (i % 3) as u8 };
        (10 + i as u64, rating)
    };
    for i in 0..COUNT {
        let (revision, rating) = latest(i);
        rate(i, revision, rating);
        rate(i, revision - 1, 0);
    }
    let _receiver = cx.update(|cx| model.update(cx, Viewer::receive_changes));
    cx.run_until_parked();
    assert!(wake.is_empty());
    assert!(inbox.pending.lock().unwrap().is_none());
    cx.read(|cx| {
        let view = model.read(cx);
        for i in 0..COUNT {
            let mark = &view.session.marks[i];
            assert_eq!((mark.revision, mark.rating), latest(i), "photo {i}");
        }
        assert_eq!(view.session.visible.len(), COUNT - 1);
        assert_eq!(view.management.dirty.len(), COUNT);
    });
    cx.quit();
    assert!(app.shutdown(Duration::from_secs(3)));
}

fn colored_mark(path: &str, revision: u64, size: usize) -> MetadataProjection {
    MetadataProjection {
        path: path.into(),
        source_revision: "s".repeat(4096),
        state_revision: revision,
        valid_at: 1,
        status: ResourceLoadStatus::Ready,
        rating: Some(3),
        color_label: Some("g".repeat(size)),
        pick_label: None,
        error: None,
    }
}

#[test]
fn mark_budget_uses_the_display_interval_and_bounds_short_batches() {
    let mut budget = MarkBudget {
        interval: Duration::from_micros(16_666),
        spent: Duration::from_millis(1),
        ..Default::default()
    };
    assert!(!budget.exhausted());
    budget.interval = Duration::from_micros(8_333);
    assert!(budget.exhausted());
    budget.spent = Duration::ZERO;
    budget.batches = 3;
    assert!(!budget.exhausted());
    budget.batches += 1;
    assert!(budget.exhausted());
}

#[cfg(feature = "quality-check")]
#[test]
fn mark_budget_resumes_on_draw_or_timeout_and_keeps_selection_live() {
    use crate::app::services::Services;
    use gpui::AppContext;

    let profile = Profile::new(true).unwrap();
    let (app, events) = OxyApp::open(profile.paths()).unwrap();
    let app = Arc::new(app);
    let services = Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
    let inbox = services.inbox.clone();
    let wake = services.changes.clone();
    let cx = gpui::TestAppContext::single();
    let tick = Duration::from_millis(16);
    let model = cx.update(|cx| {
        cx.new(|cx| {
            let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
            view.session.add(vec!["a.jpg".into(), "z.jpg".into()]);
            view.session.selected = Some(1);
            view.begin_mark_frame(Some(tick));
            view.receive_changes(cx).detach();
            view
        })
    });
    let expire = || cx.update(|cx| model.update(cx, |v, _| v.management.mark_budget.spent = tick));
    let batches = || cx.read(|cx| model.read(cx).management.mark_budget.batches);
    let revisions = || {
        cx.read(|cx| {
            let view = model.read(cx);
            [
                view.session.marks[0].revision,
                view.session.marks[1].revision,
            ]
        })
    };

    expire();
    inbox.projection(colored_mark("a.jpg", 2, 0), None);
    cx.run_until_parked();
    assert!(wake.is_empty());
    assert_eq!(revisions(), [0, 0]);
    inbox.projection(colored_mark("a.jpg", 4, 0), None);
    inbox.projection(colored_mark("a.jpg", 3, 0), None);
    inbox.tags_changed("a.jpg".into(), None);
    assert!(wake.is_empty());
    cx.update(|cx| model.update(cx, |v, _| v.begin_mark_frame(Some(tick))));
    cx.run_until_parked();
    assert_eq!(revisions(), [4, 0]);
    assert!(cx.read(|cx| model.read(cx).management.dirty.contains(&0)));

    expire();
    inbox.projection(colored_mark("a.jpg", 5, 0), None);
    cx.run_until_parked();
    inbox.projection(colored_mark("z.jpg", 6, 0), None);
    cx.run_until_parked();
    assert_eq!(revisions(), [5, 6]);
    // The selected reply drained the held batch before the next draw.
    cx.update(|cx| model.update(cx, |v, _| v.begin_mark_frame(Some(tick))));
    cx.run_until_parked();
    assert_eq!(batches(), 0);

    expire();
    inbox.projection(colored_mark("a.jpg", 7, 0), None);
    cx.run_until_parked();
    inbox.tags_changed("z.jpg".into(), None);
    cx.run_until_parked();
    assert!(cx.read(|cx| model.read(cx).management.dirty.contains(&1)));
    assert_eq!(revisions(), [7, 6]);
    inbox.projection(colored_mark("a.jpg", 8, 0), None);
    cx.run_until_parked();
    assert_eq!(revisions(), [7, 6]);
    inbox.progress();
    cx.run_until_parked();
    assert_eq!(revisions(), [8, 6]);
    // Without another draw, a drained inbox must not start an empty turn.
    let drained = batches();
    cx.executor().advance_clock(tick);
    cx.run_until_parked();
    assert_eq!(batches(), drained);

    // No redraw is guaranteed in a hidden window. Queue more than one turn.
    expire();
    for i in 0..MARK_BATCH {
        inbox.tags_changed(format!("{i}.jpg").into(), None);
    }
    inbox.tags_changed("a.jpg".into(), None);
    inbox.projection(colored_mark("a.jpg", 9, 0), None);
    cx.run_until_parked();
    assert_eq!(revisions(), [8, 6]);
    cx.executor().advance_clock(tick);
    cx.run_until_parked();
    assert_eq!(revisions(), [9, 6]);
    assert!(inbox.pending.lock().unwrap().is_none());
    assert!(wake.is_empty());

    // An urgent turn with paths left over still needs the original deadline.
    expire();
    for i in 0..MARK_BATCH {
        inbox.tags_changed(format!("{i}.jpg").into(), None);
    }
    cx.run_until_parked();
    cx.executor().advance_clock(tick / 2);
    inbox.tags_changed("z.jpg".into(), None);
    inbox.projection(colored_mark("z.jpg", 10, 0), None);
    cx.run_until_parked();
    assert_eq!(revisions(), [9, 10]);
    assert!(inbox.pending.lock().unwrap().is_some());
    cx.executor().advance_clock(tick / 2);
    cx.run_until_parked();
    assert!(inbox.pending.lock().unwrap().is_none());
    assert!(wake.is_empty());
    cx.quit();
    assert!(app.shutdown(Duration::from_secs(3)));
}

#[cfg(feature = "quality-check")]
#[test]
fn mark_budget_tracks_selection_changes_while_ordinary_paths_wait() {
    use crate::app::services::{Services, isolate_preview_registry};
    use gpui::AppContext;

    let _registry = isolate_preview_registry();
    let profile = Profile::new(true).unwrap();
    let (app, events) = OxyApp::open(profile.paths()).unwrap();
    let app = Arc::new(app);
    let services = Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
    let inbox = services.inbox.clone();
    let wake = services.changes.clone();
    let paths = ["a.jpg", "b.jpg"].map(|name| profile.paths().data_dir.join(name));
    let cx = gpui::TestAppContext::single();
    let tick = Duration::from_millis(16);
    let model = cx.update(|cx| {
        cx.new(|cx| {
            let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
            view.session.add(paths.to_vec());
            view.session.selected = Some(0);
            view.grid.shown = true;
            view.grid.images.insert(0, None);
            view.grid.images.insert(1, None);
            view.begin_mark_frame(Some(tick));
            view.management.mark_budget.spent = tick;
            view.receive_changes(cx).detach();
            view
        })
    });
    let send = |i: usize, revision| {
        inbox.projection(colored_mark(paths[i].to_str().unwrap(), revision, 0), None);
    };
    let revision = |i: usize| cx.read(|cx| model.read(cx).session.marks[i].revision);

    // A path already in the held batch becomes the selection before a draw.
    send(1, 2);
    cx.run_until_parked();
    assert_eq!(revision(1), 0);
    cx.update(|cx| model.update(cx, |v, cx| v.load(1, cx)));
    cx.run_until_parked();
    assert_eq!(revision(1), 2);

    // Next time the selected path arrives only after switching back.
    inbox.tags_changed("ordinary.jpg".into(), None);
    cx.run_until_parked();
    cx.update(|cx| model.update(cx, |v, cx| v.load(0, cx)));
    cx.run_until_parked();
    send(1, 3);
    assert!(wake.is_empty());
    send(0, 4);
    cx.run_until_parked();
    assert_eq!(revision(0), 4);
    assert_eq!(revision(1), 3);

    inbox.tags_changed("ordinary.jpg".into(), None);
    cx.run_until_parked();
    cx.update(|cx| model.update(cx, Viewer::clear_selection));
    cx.run_until_parked();
    send(0, 5);
    assert!(wake.is_empty());
    assert_eq!(revision(0), 4);
    cx.executor().advance_clock(tick);
    cx.run_until_parked();
    assert_eq!(revision(0), 5);
    cx.quit();
    assert!(app.shutdown(Duration::from_secs(3)));
}

#[test]
fn mark_batch_limits_long_labels_and_tag_paths_independently() {
    let (tx, wake) = async_channel::bounded(1);
    let inbox = Inbox::new(tx);
    let selected = Path::new("z.jpg");
    let mut old_bytes = 0;
    let mut tag_paths = BTreeSet::new();
    for i in 0..64 {
        let value = colored_mark(&format!("{i:02}.jpg"), 1, 4096);
        old_bytes += size_of::<(PathBuf, (MetadataProjection, EditReceipt))>()
            + value.path.clone().capacity()
            + value.path.capacity()
            + value.source_revision.capacity()
            + value.color_label.as_ref().unwrap().capacity();
        inbox.projection(value, None);
        let path = PathBuf::from(format!("{i:02}-{}", "t".repeat(3072)));
        tag_paths.insert(path.clone());
        inbox.tags_changed(path.clone(), None);
        inbox.tags_changed(path, None);
    }
    let new_bytes = inbox
        .pending
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .projections
        .bytes;
    assert!(new_bytes < old_bytes);
    inbox.projection(colored_mark("z.jpg", 1, 0), None);
    inbox.projection(colored_mark("z.jpg", 3, MARK_BATCH_BYTES + 1), None);
    inbox.projection(colored_mark("z.jpg", 2, 1), None);
    inbox.tags_changed(selected.into(), None);
    assert!(inbox.defer_summaries());
    wake.try_recv().unwrap();
    let first = inbox.take(Some(selected)).unwrap();
    assert_eq!(first.projections.entries.len(), 1);
    let (mark, _) = &first.projections.entries[selected];
    assert_eq!(mark.state_revision, 3);
    assert_eq!(
        mark.color_label.as_ref().unwrap().len(),
        MARK_BATCH_BYTES + 1
    );
    assert!(first.tags.entries.contains_key(selected));
    assert!(first.tags.entries.len() > 1 && first.tags.bytes <= MARK_BATCH_BYTES);
    println!(
        "marks=64 previous={old_bytes} compact={new_bytes} first_tags={}",
        first.tags.entries.len()
    );
    tag_paths.insert(selected.to_owned());
    let mut tags = first.tags.entries.into_keys().collect::<BTreeSet<_>>();
    let mut marks = BTreeSet::new();
    let mut bytes = 0;
    while wake.try_recv().is_ok() {
        let batch = inbox.take(None).unwrap();
        assert!(batch.tags.bytes <= MARK_BATCH_BYTES);
        assert!(batch.projections.bytes <= MARK_BATCH_BYTES);
        bytes += batch.projections.bytes;
        tags.extend(batch.tags.entries.into_keys());
        for (path, (mark, _)) in batch.projections.entries {
            assert_eq!(mark.color_label.as_deref(), Some("g".repeat(4096).as_str()));
            assert!(marks.insert(path));
        }
    }
    assert_eq!(bytes, new_bytes);
    assert_eq!(marks.len(), 64);
    assert_eq!(tags, tag_paths);
    assert!(!inbox.defer_summaries());
    assert!(inbox.take(None).is_none());
}

#[test]
fn mark_batch_wakes_deferred_summaries_when_an_oversized_label_is_replaced() {
    let (tx, _wake) = async_channel::bounded(1);
    let inbox = Inbox::new(tx);
    inbox.projection(colored_mark("a", 1, MARK_BATCH_BYTES), None);
    inbox.projection(colored_mark("b", 1, 0), None);
    assert!(inbox.defer_summaries());
    inbox.projection(colored_mark("a", 2, 1), None);
    let batch = inbox.take(None).unwrap();
    assert!(batch.redraw);
    assert!(batch.projections.bytes < 1024);
    assert_eq!(batch.projections.entries.len(), 2);
    assert!(!inbox.defer_summaries());
}

#[test]
fn refilling_the_first_paths_cannot_hide_waiting_marks_or_tags() {
    let (tx, wake) = async_channel::bounded(1);
    let inbox = Inbox::new(tx);
    let selected = Path::new("selected.jpg");
    let add = |name: &str, revision| {
        inbox.projection(colored_mark(name, revision, 1), None);
        inbox.tags_changed(name.into(), None);
    };
    let early = |i| format!("a-{i:04}.jpg");
    let late = |i| format!("z-{i:04}.jpg");
    for i in 0..MARK_BATCH - 1 {
        add(&late(i), 1);
    }
    // The selected path arrives again after every turn, as do all
    // paths that would fill the rest of the batch in lexical order.
    for revision in 1..=4 {
        add("selected.jpg", revision);
        for i in 0..MARK_BATCH - 1 {
            add(&early(i), revision);
        }
        if revision == 2 {
            add(&late(4), 5);
            add(&late(4), 3);
        }
        wake.try_recv().unwrap();
        let batch = inbox.take(Some(selected)).unwrap();
        assert_eq!(batch.projections.entries.len(), MARK_BATCH);
        assert_eq!(batch.tags.entries.len(), MARK_BATCH);
        assert_eq!(
            batch.projections.entries[selected].0.state_revision,
            revision
        );
        assert!(batch.tags.entries.contains_key(selected));
        for i in 0..MARK_BATCH - 1 {
            let path = PathBuf::from(if revision == 2 { late(i) } else { early(i) });
            let expected = if revision == 2 {
                if i == 4 { 5 } else { 1 }
            } else {
                revision
            };
            assert_eq!(batch.projections.entries[&path].0.state_revision, expected);
            assert!(batch.tags.entries.contains_key(&path));
        }
        if revision == 2 {
            assert!(wake.is_full());
        }
    }
    assert!(wake.is_empty());
    assert!(inbox.take(None).is_none());
}

#[test]
fn waiting_paths_keep_their_budget_when_the_selection_changes() {
    let inbox = Inbox::new(async_channel::bounded(1).0);
    let add = |path, revision, size| inbox.projection(colored_mark(path, revision, size), None);
    add("a", 1, MARK_BATCH_BYTES);
    add("y", 1, 1);
    add("z", 1, 1);
    assert_eq!(inbox.take(None).unwrap().projections.entries.len(), 1);
    add("a", 2, 1);
    add("b", 2, 1);
    add("y", 2, MARK_BATCH_BYTES / 2);
    add("z", 3, MARK_BATCH_BYTES / 2);

    // A waiting path can become the selection. The first waiting
    // ordinary mark no longer fits next to it, even though a and b do.
    let next = inbox.take(Some(Path::new("z"))).unwrap().projections;
    assert_eq!(next.entries.len(), 1);
    assert_eq!(next.entries[Path::new("z")].0.state_revision, 3);
    assert!(next.bytes <= MARK_BATCH_BYTES);
    add("a", 3, MARK_BATCH_BYTES / 2);
    let next = inbox.take(Some(Path::new("b"))).unwrap().projections;
    assert_eq!(next.entries.len(), 2);
    assert!(next.entries.contains_key(Path::new("b")));
    assert_eq!(next.entries[Path::new("y")].0.state_revision, 2);
    assert!(next.bytes <= MARK_BATCH_BYTES);
    let last = inbox.take(None).unwrap().projections;
    assert_eq!(last.entries.len(), 1);
    assert_eq!(last.entries[Path::new("a")].0.state_revision, 3);
    assert_eq!(
        last.bytes,
        size_of::<(PathBuf, (MarkUpdate, EditReceipt))>()
            + last.entries.first_key_value().unwrap().0.capacity()
            + MARK_BATCH_BYTES / 2
    );
    assert!(inbox.take(None).is_none());
}

#[test]
fn later_tag_edits_cannot_postpone_summaries_indefinitely() {
    let (tx, _wake) = async_channel::bounded(1);
    let inbox = Inbox::new(tx);
    let add = |i: usize| inbox.tags_changed(format!("photo-{i:04}.jpg").into(), None);
    (0..MARK_BATCH).for_each(add);
    assert!(!inbox.defer_summaries());
    add(MARK_BATCH);
    for i in 1..=3 {
        // The admission decision sees 257 paths. Another 256 edits
        // arrive before the next turn. These must count towards a later wait.
        assert!(inbox.defer_summaries());
        (1..=MARK_BATCH).for_each(|j| add(i * MARK_BATCH + j));
        assert!(inbox.defer_summaries());
        assert_eq!(inbox.take(None).unwrap().tags.entries.len(), MARK_BATCH);
        assert!(!inbox.defer_summaries());
    }
    // A busy event thread must never block admission on the UI thread.
    let _busy = inbox.pending.lock().unwrap();
    assert!(!inbox.defer_summaries());
}

#[cfg(feature = "quality-check")]
#[test]
fn background_summaries_wait_for_duplicate_marks_and_resume_once() {
    use crate::app::services::Services;
    use gpui::AppContext;

    let profile = Profile::new(true).unwrap();
    let (app, events) = OxyApp::open(profile.paths()).unwrap();
    let app = Arc::new(app);
    let services = Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
    let inbox = services.inbox.clone();
    let wake = services.changes.clone();
    let cx = gpui::TestAppContext::single();
    let folder = profile.paths().data_dir;
    let model = cx.update(|cx| {
        cx.new(|cx| {
            let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
            for i in 0..=MARK_BATCH * 2 {
                let path = folder.join(format!("{i}.jpg"));
                view.session.push(path.clone(), Default::default());
                view.grid.images.insert(i, None);
                inbox.projection(
                    MetadataProjection {
                        path,
                        source_revision: "source".into(),
                        state_revision: 1,
                        valid_at: 1,
                        status: ResourceLoadStatus::Ready,
                        rating: None,
                        color_label: None,
                        pick_label: None,
                        error: None,
                    },
                    None,
                );
            }
            view.grid.shown = false;
            view.session.selected = Some(MARK_BATCH * 2);
            view
        })
    });
    let (tx, notifications) = async_channel::unbounded();
    let _observer = cx.update(|cx| cx.observe(&model, move |_, _| tx.try_send(()).unwrap()));
    let drain = || {
        wake.try_recv().unwrap();
        cx.update(|cx| model.update(cx, Viewer::apply_changes));
    };

    for _ in 0..2 {
        cx.update(|cx| {
            model.update(cx, |view, cx| {
                view.summaries(cx);
                assert_eq!(view.management.cursor, 0);
                assert!(!view.management.reading);
            });
        });
        assert!(notifications.is_empty());
        drain();
    }
    assert_eq!(notifications.len(), 1);
    drain();
    assert_eq!(notifications.len(), 1);
    assert!(wake.is_empty());
    cx.update(|cx| {
        model.update(cx, |view, cx| {
            assert!(
                view.session
                    .indices()
                    .all(|i| view.session.marks[i].revision == 1)
            );
            view.summaries(cx);
            assert_eq!(view.management.cursor, Management::SUMMARY_BATCH);
            assert!(view.management.reading);
        });
    });
    cx.quit();
    assert!(app.shutdown(Duration::from_secs(3)));
}

#[cfg(feature = "quality-check")]
#[test]
fn warm_cursor_waits_for_the_latest_reader_wake_without_an_inbox_consumer() {
    use crate::app::services::Services;
    use gpui::AppContext;

    let profile = Profile::new(true).unwrap();
    let (app, events) = OxyApp::open(profile.paths()).unwrap();
    let app = Arc::new(app);
    let services = Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
    let cx = gpui::TestAppContext::single();
    let model = cx.update(|cx| {
        cx.new(|cx| {
            let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
            for i in 0..96 {
                view.session.push(
                    profile.paths().data_dir.join(format!("{i}.jpg")),
                    Default::default(),
                );
                view.grid.images.insert(i, None);
            }
            view.grid.shown = false;
            view.session.selected = Some(95);
            view
        })
    });
    let (tx, notifications) = async_channel::unbounded();
    let _observer = cx.update(|cx| cx.observe(&model, move |_, _| tx.try_send(()).unwrap()));
    let pause = || {
        let (wake, ready) = async_channel::bounded(1);
        cx.update(|cx| {
            model.update(cx, |view, cx| {
                view.wait_for_reader(
                    async move {
                        let _ = ready.recv().await;
                    },
                    cx,
                );
                view.summaries(cx);
                assert_eq!(view.management.cursor, 0);
                assert!(!view.management.reading);
            });
        });
        wake
    };
    let old = pause();
    cx.update(|cx| {
        model.update(cx, |view, cx| {
            view.grid.shown = true;
            view.session.selected = None;
            for filters in [
                Filters {
                    videos_only: true,
                    ..Default::default()
                },
                Filters {
                    extension: Some("arw".into()),
                    ..Default::default()
                },
            ] {
                view.session.filters = filters;
                view.session.filter(String::new());
                assert!(view.session.visible.is_empty());
                view.summaries(cx);
                assert_eq!(
                    view.management.cursor, 0,
                    "path-only filter bypassed the reader backlog"
                );
                assert!(!view.management.reading);
            }
        });
    });
    // A visible batch replaced a previous subscription before its wake ran.
    old.try_send(()).unwrap();
    let current = pause();
    cx.run_until_parked();
    assert!(notifications.is_empty());
    current.try_send(()).unwrap();
    cx.run_until_parked();
    assert_eq!(notifications.len(), 1);
    cx.update(|cx| {
        model.update(cx, |view, cx| {
            assert!(view.management.warm_wait.is_none());
            // Even a grid with no virtual rows must resume warming.
            assert!(view.session.visible.is_empty());
            view.summaries(cx);
            assert_eq!(view.management.cursor, Management::SUMMARY_BATCH);
            assert!(view.management.reading);
            view.grid.epoch += 1;
            view.management.reset();
            view.session.filters = Filters::default();
            view.session.filter(String::new());
            view.grid.shown = false;
        });
    });

    let _paused = pause();
    cx.update(|cx| {
        model.update(cx, |view, cx| {
            // Selection, retries and committed tags still share a foreground turn.
            view.session.selected = Some(3);
            view.management.retry.insert(70);
            view.management.dirty.insert(71);
            view.summaries(cx);
            assert_eq!(view.management.cursor, Management::SUMMARY_BATCH);
            assert!(view.management.reading);
            assert!(view.management.retry.is_empty() && view.management.dirty.is_empty());
            view.grid.epoch += 1;
            view.management.reset();
            assert!(view.management.warm_wait.is_none());
            // An offscreen grid selection gets no reserved slot. The same
            // photo in Loupe is visible even with no filmstrip cells.
            for grid in [true, false] {
                view.grid.shown = grid;
                view.session.selected = Some(95);
                view.management.cursor = 96;
                view.management.retry.extend(0..64);
                view.management.dirty.insert(95);
                view.summaries(cx);
                assert!(view.management.reading);
                assert_eq!(view.management.dirty.contains(&95), grid);
                assert_eq!(view.management.retry.pop_first(), (!grid).then_some(63));
                assert!(view.management.retry.is_empty());
                view.grid.epoch += 1;
                view.management.reset();
            }
        });
    });
    cx.run_until_parked();
    assert_eq!(notifications.len(), 1);
    cx.quit();
    assert!(app.shutdown(Duration::from_secs(3)));
}

#[cfg(feature = "quality-check")]
#[test]
fn indexed_filters_only_promote_visible_and_selected_summaries() {
    use crate::app::services::Services;
    use gpui::AppContext;

    let profile = Profile::new(true).unwrap();
    let (app, events) = OxyApp::open(profile.paths()).unwrap();
    let app = Arc::new(app);
    let services = Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
    let cx = gpui::TestAppContext::single();
    let (wake, ready) = async_channel::bounded(1);
    let model = cx.update(|cx| {
        cx.new(|cx| {
            let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
            view.grid.shown = true;
            view.session.indexed = true;
            view.session.filters.tags = vec![7];
            view.session.filter("photo".into());
            for i in 0..96 {
                view.session.push(
                    profile.paths().data_dir.join(format!("photo-{i}.jpg")),
                    Default::default(),
                );
                view.grid.images.insert(i, None);
            }
            // The catalog query supplied these matches before local marks arrived.
            assert_eq!(view.session.visible.len(), 96);
            view.wait_for_reader(
                async move {
                    ready.recv().await.unwrap();
                },
                cx,
            );
            view.summaries(cx);
            assert_eq!(view.management.cursor, 0);
            assert!(!view.management.reading);
            view
        })
    });
    wake.try_send(()).unwrap();
    cx.run_until_parked();
    cx.update(|cx| {
        model.update(cx, |view, cx| {
            assert!(view.management.warm_wait.is_none());
            view.summaries(cx);
            assert_eq!(view.management.cursor, Management::SUMMARY_BATCH);
            for (indexed, viewport, selected) in [
                (true, 70..73, None),
                (true, 0..0, Some(3)),
                (false, 0..0, None),
            ] {
                view.grid.epoch += 1;
                view.management.reset();
                view.session.indexed = indexed;
                view.session.selected = selected;
                view.session.filter("photo".into());
                assert_eq!(view.session.visible.is_empty(), !indexed);
                view.photo_viewport(viewport.clone());
                view.wait_for_reader(std::future::pending(), cx);
                view.summaries(cx);
                assert!(view.management.reading);
                if viewport.is_empty() {
                    // Selection and a local tag filter each bypass the backlog.
                    assert_eq!(view.management.cursor, Management::SUMMARY_BATCH);
                } else {
                    assert_eq!(view.management.cursor, 0);
                    assert_eq!(view.management.ahead, viewport.collect());
                }
            }
        });
    });
    cx.quit();
    assert!(app.shutdown(Duration::from_secs(3)));
}

#[cfg(feature = "quality-check")]
#[test]
fn filmstrip_summaries_use_the_new_viewport_before_background_reads() {
    use crate::app::services::{Services, isolate_preview_registry};
    use gpui::{AppContext, px, size};
    use gpui_kit::base::Root;

    let _registry = isolate_preview_registry();
    let profile = Profile::new(true).unwrap();
    let (app, events) = OxyApp::open(profile.paths()).unwrap();
    let app = Arc::new(app);
    let services = Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
    let mut cx = gpui::TestAppContext::single();
    cx.update(crate::ui::theme::init);
    let folder = profile.paths().data_dir;
    let model = cx.update(|cx| {
        cx.new(|cx| {
            let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
            for i in 0..128 {
                view.session
                    .push(folder.join(format!("{i}.jpg")), Default::default());
                view.grid.images.insert(i, None);
            }
            view.grid.shown = false;
            view.grid.thumbnail_motion();
            view.photo_viewport(0..8);
            view.management.cursor = 32;
            // The next draw recenters the strip while Full is in progress.
            view.session.selected = Some(94);
            view.zoom = true;
            view.loupe.started = Some(std::time::Instant::now());
            view
        })
    });
    let window = cx.open_window(size(px(1080.), px(640.)), |window, cx| {
        Root::new(model.clone(), window, cx)
    });
    let redraw = |cx: &mut gpui::TestAppContext| {
        cx.update_window(window.into(), |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        })
        .unwrap();
    };
    // A tag backlog must not delay a new viewport or the standalone loupe.
    cx.read(|cx| {
        let view = model.read(cx);
        for i in 0..=MARK_BATCH {
            view.services
                .inbox
                .tags_changed(folder.join(format!("{i}.jpg")), None);
        }
    });
    // Redraw before allowing a worker reply to reach the UI.
    redraw(&mut cx);
    cx.read(|cx| {
        let view = model.read(cx);
        let visible = view.grid.thumbnail_range();
        assert!(visible.start > 64 && visible.contains(&94));
        assert!(view.management.reading);
        assert_eq!(view.management.cursor, 32);
        assert_eq!(view.management.ahead, visible.collect());
    });
    // Without a strip there is no later viewport measurement to start a batch.
    cx.update(|cx| {
        model.update(cx, |view, cx| {
            view.clear_folder(cx);
            view.grid.shown = false;
            view.session.selected = view.session.add(vec![folder.join("one.jpg")]);
            view.grid.images.insert(0, None);
        });
    });
    redraw(&mut cx);
    cx.read(|cx| {
        let view = model.read(cx);
        assert!(view.management.reading);
        assert_eq!(view.management.cursor, 1);
    });
    cx.quit();
    assert!(app.shutdown(Duration::from_secs(3)));
}

#[cfg(feature = "quality-check")]
#[test]
fn manual_scan_progress_only_wakes_visible_controls_or_other_changes() {
    use crate::app::services::Services;
    use gpui::AppContext;
    use oxy_core::events::CoreEvent;
    use std::time::Instant;

    let profile = Profile::new(true).unwrap();
    let (app, events) = OxyApp::open(profile.paths()).unwrap();
    let app = Arc::new(app);
    let services = Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
    let changes = services.changes.clone();
    let cx = gpui::TestAppContext::single();
    let model = cx.update(|cx| {
        cx.new(|cx| {
            let mut view = Viewer::new(services, Default::default(), cx.focus_handle(), cx);
            view.session.selected = view.session.add(vec!["photo.jpg".into()]);
            view.grid.shown = false;
            view.zoom = true;
            view
        })
    });
    let (wake, notifications) = async_channel::unbounded();
    let _observer = cx.update(|cx| cx.observe(&model, move |_, _| wake.try_send(()).unwrap()));
    let deliver = |event, configure: fn(&mut Viewer)| {
        app.runtime.publish(event).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while changes.is_empty() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(1));
        }
        cx.update(|cx| {
            model.update(cx, |view, cx| {
                configure(view);
                changes.try_recv().unwrap();
                view.apply_changes(cx);
            });
        });
    };
    let progress = || CoreEvent::TagScanProgress(app.tag_scan.status());
    deliver(progress(), |_| {});
    assert!(notifications.is_empty());
    deliver(progress(), |v| {
        v.settings.page = crate::settings::Section::Library;
        v.settings.open = true;
    });
    assert_eq!(notifications.len(), 1);
    deliver(progress(), |v| {
        v.settings.open = false;
        v.catalog.active = true;
    });
    assert_eq!(notifications.len(), 2);
    deliver(progress(), |v| {
        v.catalog.active = false;
        v.services.inbox.scanned("folder".into());
    });
    cx.read(|cx| assert!(model.read(cx).management.dirty.contains(&0)));
    assert_eq!(notifications.len(), 3);
    deliver(CoreEvent::InputConfigChanged, |_| {});
    assert_eq!(notifications.len(), 4);
    deliver(progress(), |v| v.services.inbox.progress());
    assert_eq!(notifications.len(), 5);
    cx.quit();
    assert!(app.shutdown(Duration::from_secs(3)));
}

#[test]
fn scans_elsewhere_refresh_picker_without_restarting_photo_summaries() {
    let mut state = Management {
        tags_loaded: true,
        reading: true,
        cursor: 64,
        ahead: [90, 91].into(),
        ..Default::default()
    };
    let inbox = Inbox::new(async_channel::bounded(1).0);
    for name in ["b", "c", "b"] {
        inbox.scanned(name.into());
    }
    let changes = inbox.take(None).unwrap();
    assert_eq!(changes.scanned.len(), 2);
    let revision = state.tag_revision;
    state.apply_scans(&changes.scanned, Some(Path::new("a")), Some(3));
    assert_ne!(state.tag_revision, revision);
    assert!(state.refresh_vocabulary && !state.tags_loaded);
    assert!(state.dirty.is_empty());
    assert_eq!(state.cursor, 64);
    assert!(state.summary_batch(&[3, 90, 91], 64, false).0.is_empty());
    assert_eq!(state.summary_batch(&[91, 92], 64, false).0, [92].into());

    inbox.scanned("a".into());
    inbox.scanned("b".into());
    let changes = inbox.take(None).unwrap();
    state.apply_scans(&changes.scanned, Some(Path::new("a")), Some(3));
    assert_eq!(state.dirty, [3].into());
    assert_eq!(state.cursor, 0);
    assert_eq!(state.summary_batch(&[90, 91], 64, false).0, [90, 91].into());
}

#[test]
fn unknown_or_overflowing_scan_scope_keeps_full_refresh() {
    let mut state = Management {
        cursor: 64,
        ..Default::default()
    };
    state.apply_scans(&["b".into()].into(), None, None);
    assert_eq!(state.cursor, 0);
    let inbox = Inbox::new(async_channel::bounded(1).0);
    for i in 0..=SCAN_DIRECTORY_LIMIT {
        inbox.scanned(i.to_string().into());
    }
    let changes = inbox.take(None).unwrap();
    assert_eq!(changes.scanned.len(), SCAN_DIRECTORY_LIMIT);
    state.cursor = 64;
    state.apply_scans(&changes.scanned, Some(Path::new("other")), None);
    assert_eq!(state.cursor, 0);
}

#[test]
fn offscreen_thumbnails_resume_idle_summaries_through_the_last_partial_batch() {
    let mut state = Management::default();
    let visible = [0, 1, 2, 3];
    let (mut seen, priority) = state.summary_batch(&visible, 0, false);
    assert_eq!(priority, MetadataRequestPriority::Visible);
    let mut wakes = Vec::new();
    for retained in 1..=100 {
        if state.summaries_due(retained, 100) {
            wakes.push(retained);
            state.reading = true;
            assert!(!state.summaries_due(retained, 100));
            let (batch, priority) = state.summary_batch(&visible, retained, false);
            assert_eq!(priority, MetadataRequestPriority::Background);
            assert!(seen.is_disjoint(&batch));
            seen.extend(batch);
            state.reading = false;
        }
    }
    assert_eq!(wakes, [32, 64, 96, 100]);
    assert_eq!(seen, (0..100).collect());
    assert!(!state.summaries_due(120, 100));
    assert!(state.summaries_due(120, 120));
}

#[test]
fn tag_batch_does_not_repeat_visible_rows_after_a_bulk_edit() {
    let mut session = Session::default();
    session.add((0..64).map(|i| format!("{i}.jpg").into()).collect());
    let mut state = Management {
        cursor: 32,
        ..Default::default()
    };
    state.committed_tag(&mut session, (0..64).collect(), 7, true);
    let visible = &session.visible[32..];
    let (mut requests, priority) = state.summary_batch(visible, 64, false);
    assert_eq!(priority, MetadataRequestPriority::Visible);
    assert_eq!(requests, (32..64).collect());
    assert_eq!(state.tag_batch(&mut requests, Some(63)), (0..64).collect());

    // The sequential pass skips the same visible rows. No tag-only read
    // should remain after the first batch covered the whole edit.
    let (mut next, _) = state.summary_batch(visible, 64, false);
    assert!(next.is_empty());
    assert!(state.tag_batch(&mut next, Some(63)).is_empty());
}

#[test]
fn tag_batch_refreshes_the_selected_photo_before_the_bulk_backlog() {
    let mut state = Management {
        cursor: 4096,
        dirty: (0..4096).collect(),
        ..Default::default()
    };
    let selected = 4095;
    let mut refreshed = None;
    let mut seen = BTreeSet::new();
    for batch in 1..=64 {
        let (mut requests, _) = state.summary_batch(&[selected], 4096, false);
        assert!(requests.is_empty());
        let indices = state.tag_batch(&mut requests, Some(selected));
        if indices.contains(&selected) {
            refreshed = Some(batch);
        }
        assert_eq!(indices.len(), 64);
        assert!(seen.is_disjoint(&indices));
        seen.extend(indices);
    }
    assert!(state.dirty.is_empty());
    assert_eq!(refreshed, Some(1));
}

#[test]
fn tag_batch_admits_the_selected_photo_with_a_full_retry_queue() {
    const SELECTED: usize = 4095;
    // The Loupe photo is outside the filmstrip viewport. It may also
    // need a metadata retry after its tag changed.
    for retry_selected in [false, true] {
        let mut state = Management {
            cursor: SELECTED + 1,
            retry: (0..SELECTED + usize::from(retry_selected)).collect(),
            dirty: [SELECTED].into(),
            ..Default::default()
        };
        let mut seen = BTreeSet::new();
        let mut selection_batch = None;
        for turn in 1..=64 {
            let (mut requests, _) = state.summary_batch(&[], state.cursor, false);
            let tags = state.tag_batch(&mut requests, Some(SELECTED));
            if tags.contains(&SELECTED) {
                selection_batch = Some(turn);
                assert_eq!(requests.contains(&SELECTED), retry_selected);
            }
            if turn == 1 {
                assert_eq!(tags, (0..63).chain([SELECTED]).collect());
            }
            assert_eq!(tags.len(), Management::TAG_BATCH);
            assert!(requests.is_subset(&tags) && seen.is_disjoint(&tags));
            seen.extend(tags);
        }
        assert!(state.retry.is_empty() && state.dirty.is_empty());
        assert_eq!(seen, (0..=SELECTED).collect());
        assert_eq!(selection_batch, Some(1), "retry_selected={retry_selected}");
    }
}

#[test]
fn tag_batch_keeps_overflow_and_changes_during_the_read() {
    let mut state = Management {
        dirty: (0..66).collect(),
        ..Default::default()
    };
    // An already admitted batch is never displaced or expanded.
    let mut requests = (1..65).collect();
    let batch = state.tag_batch(&mut requests, Some(65));
    assert_eq!(batch, requests);
    state.dirty.insert(42);
    assert!(state.apply_summary_rows(&mut Session::default(), batch, 0, vec![], vec![]));
    assert_eq!(
        state.tag_batch(&mut BTreeSet::new(), None),
        [0, 42, 65].into()
    );
}

#[test]
fn summary_vocabulary_restores_parents_and_checks_saved_filters_on_reuse() {
    let mut state = Management::default();
    let vocabulary = vec![
        CustomTag {
            id: 1,
            parent_id: None,
            name: "Trip".into(),
            path: "Trip".into(),
            sort_order: 0,
            usage_count: Some(0),
            last_used_at: None,
        },
        CustomTag {
            id: 7,
            parent_id: Some(1),
            name: "Sea".into(),
            path: "Trip|Sea".into(),
            sort_order: 0,
            usage_count: Some(1),
            last_used_at: Some(12),
        },
    ];
    let tags = Arc::new(TagVocabulary::from(vocabulary.clone()));
    let folder = || {
        let mut session = Session::default();
        session.add(vec!["a.jpg".into()]);
        session.marks[0].tags = vec![7];
        session.filters.tags = vec![1];
        session.filter(String::new());
        assert!(session.visible.is_empty());
        session
    };
    let mut session = folder();
    assert!(state.apply_vocabulary(&mut session, Arc::clone(&tags)));
    assert_eq!(session.visible, [0]);
    state.reset();
    let mut next = folder();
    assert!(!state.apply_vocabulary(&mut next, Arc::clone(&tags)));
    assert_eq!(next.visible, [0]);
    next.filters.tags = vec![99];
    next.filters.any = true;
    next.filter(String::new());
    assert!(next.visible.is_empty());
    assert!(!state.apply_vocabulary(&mut next, Arc::clone(&tags)));
    assert!(next.filters.tags.is_empty() && !next.filters.any);
    assert_eq!(next.visible, [0]);
    state.set_tags(vocabulary);
    let mut fresh = folder();
    assert!(!state.apply_vocabulary(&mut fresh, Arc::clone(&tags)));
    assert!(Arc::ptr_eq(&state.tags, &tags));
    assert_eq!(fresh.visible, [0]);
}

#[test]
fn committed_tag_updates_frozen_targets_and_filmstrip_without_reloading_details() {
    let mut session = Session::default();
    session.add(["a.jpg", "b.jpg", "c.jpg"].map(PathBuf::from).to_vec());
    session.selected = Some(1);
    session.filters.tags = vec![7];
    session.filter(String::new());
    let mut state = Management::default();
    let mut tag = CustomTag {
        id: 7,
        parent_id: Some(1),
        name: "海".into(),
        path: "旅行|海".into(),
        sort_order: 0,
        usage_count: None,
        last_used_at: None,
    };
    state.set_tags(vec![tag.clone()]);
    state.committed_tag(&mut session, vec![0, 2], 7, true);
    state.committed_tag(&mut session, vec![0], 7, true);
    assert_eq!(session.visible, [0, 2]);
    assert_eq!(session.selected, Some(1));
    assert_eq!(session.marks[0].tags, [7]);
    assert!(session.marks[1].tags.is_empty());
    assert_eq!(state.dirty, BTreeSet::from([0, 2]));
    assert_eq!(state.tag(session.marks[2].tags[0]).unwrap().name, "海");
    tag.name = "海边".into();
    state.set_tags(vec![tag]);
    assert_eq!(state.tag(7).unwrap().name, "海边");
    state.set_tags(Vec::new());
    assert!(state.tag(7).is_none());
}

#[test]
fn committed_tag_merges_unsorted_targets_and_rechecks_existing_assignments() {
    let mut session = Session::default();
    session.add((0..8).map(|i| format!("{i}.jpg").into()).collect());
    for marks in session.marks.iter_mut() {
        marks.embedded_tags = Some(false);
    }
    session.marks[2].tags = vec![7];
    session.selected = Some(7);
    session.filters.tag_presence = TagPresence::Untagged;
    session.filter(String::new());
    session.hide_pending(&["5.jpg".into()]);
    assert_eq!(session.visible, [0, 1, 3, 4, 6, 7]);
    session.matches_changed_from = None;

    let mut state = Management::default();
    state.committed_tag(&mut session, vec![6, 5, 3, 2, 1, 1], 7, true);
    assert_eq!(session.visible, [0, 4, 7]);
    assert_eq!(session.matches_changed_from, Some(1));
    assert_eq!(session.selected, Some(7));
    assert_eq!(state.last_tag, Some(7));
    assert_eq!(state.dirty, [1, 2, 3, 5, 6].into());
    for &i in &state.dirty {
        assert_eq!(session.marks[i].tags, [7]);
    }

    // A removed manual tag might still have another source in Core.
    state.dirty.clear();
    state.committed_tag(&mut session, vec![1, 2], 7, false);
    assert_eq!(state.dirty, [1, 2].into());
    assert_eq!(session.marks[1].tags, [7]);
    assert_eq!(session.visible, [0, 4, 7]);
}

#[test]
fn summary_rows_drop_loading_but_preserve_failures_and_ready_marks() {
    let (tx, wake) = async_channel::bounded(1);
    let inbox = Inbox::new(tx);
    let mut loading = colored_mark("a.jpg", 1, 256);
    loading.status = ResourceLoadStatus::Loading;
    inbox.projection(loading.clone(), None);
    assert!(wake.is_empty() && inbox.take(None).is_none());
    let pending: Vec<_> = (0..Management::SUMMARY_BATCH)
        .filter_map(|_| MarkUpdate::from_projection(loading.clone()))
        .collect();
    assert!(pending.is_empty() && pending.capacity() == 0);

    let mut failed = colored_mark("b.jpg", 3, 1024);
    failed.status = ResourceLoadStatus::Error;
    failed.error = Some("failed".repeat(512));
    let mut stale = failed.clone();
    stale.path = "a.jpg".into();
    let ready = colored_mark("a.jpg", 4, 4096);
    let color = ready.color_label.as_ref().unwrap().as_ptr();
    let rows = [loading, ready, failed, stale]
        .into_iter()
        .filter_map(MarkUpdate::from_projection)
        .collect::<Vec<_>>();
    assert_eq!(rows.len(), 3);
    assert!(rows[1].1.color_label.is_none());
    let mut session = Session::default();
    session.add(vec!["a.jpg".into(), "b.jpg".into()]);
    let mut state = Management::default();
    assert!(state.apply_summary_rows(&mut session, [0, 1].into(), 0, rows, vec![]));
    assert_eq!(session.marks[0].revision, 4);
    assert_eq!(session.marks[0].color.as_ref().unwrap().as_ptr(), color);
    assert_eq!(session.marks[1].rating, 0);
    assert_eq!(state.failed, [1].into());
}

#[test]
fn summary_rows_filter_final_marks_and_keep_metadata_when_tags_are_stale() {
    let mut session = Session::default();
    session.add(["a.jpg", "b.jpg", "c.jpg"].map(PathBuf::from).to_vec());
    session.marks[0].embedded_tags = Some(false);
    session.marks[2].embedded_tags = Some(false);
    session.marks[2].rating = 4;
    session.filters.tag_presence = TagPresence::Untagged;
    session.filters.minimum = 3;
    session.filter(String::new());
    assert_eq!(session.visible, [2]);
    session.matches_changed_from = None;

    let mut state = Management::default();
    let projection = |path: &str, rating, state_revision| {
        MarkUpdate::from_projection(MetadataProjection {
            path: path.into(),
            source_revision: "source".into(),
            state_revision,
            valid_at: 1,
            status: ResourceLoadStatus::Ready,
            rating: Some(rating),
            color_label: None,
            pick_label: None,
            error: None,
        })
        .unwrap()
    };
    let row = |path: &str, ids, embedded_version| AssetTagSummary {
        path: path.into(),
        ids,
        embedded_version,
    };
    assert!(state.apply_summary_rows(
        &mut session,
        [0, 1, 2].into(),
        0,
        vec![projection("a.jpg", 5, 1), projection("b.jpg", 5, 1)],
        vec![
            row("a.jpg", vec![7], None),
            row("b.jpg", vec![], None),
            row("c.jpg", vec![], Some((10, 20))),
        ],
    ));
    // The rating alone would have temporarily exposed a.jpg.
    assert_eq!(session.matches_changed_from, Some(1));
    assert_eq!(session.visible, [1]);

    state.tag_revision += 1;
    assert!(!state.apply_summary_rows(
        &mut session,
        [0, 1].into(),
        0,
        vec![projection("b.jpg", 1, 2)],
        vec![row("a.jpg", vec![], None), row("b.jpg", vec![7], None)],
    ));
    assert_eq!(session.marks[0].tags, [7]);
    assert!(session.marks[1].tags.is_empty());
    assert_eq!(session.marks[1].rating, 1);
    assert!(session.visible.is_empty());
    assert_eq!(state.dirty, [0, 1].into());
}

#[test]
fn tag_presence_cycles_and_tracks_summaries_and_committed_tags() {
    let mut session = Session::default();
    session.add(
        ["a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.mov"]
            .map(PathBuf::from)
            .to_vec(),
    );
    assert_eq!(session.filters.tag_presence, TagPresence::All);
    session.filters.cycle_tag_presence();
    session.filter(String::new());
    assert_eq!(session.filters.tag_presence, TagPresence::Tagged);
    assert!(session.visible.is_empty());
    for i in 0..4 {
        session.marks[i].embedded_tags = Some(i == 1);
        session.marks[i].rating = if i == 2 { 1 } else { 4 };
        session.refresh_match(i);
    }
    assert_eq!(session.visible, [1]);
    session.filters.cycle_tag_presence();
    session.filter(String::new());
    assert_eq!(session.filters.tag_presence, TagPresence::Untagged);
    assert_eq!(session.visible, [0, 2, 3, 4]);
    session.filters.minimum = 3;
    session.filter(String::new());
    assert_eq!(session.visible, [0, 3]);
    Management::default().committed_tag(&mut session, vec![0], 7, true);
    assert_eq!(session.visible, [3]);
    session.filters.cycle_tag_presence();
    session.filter(String::new());
    assert_eq!(session.filters.tag_presence, TagPresence::All);
    assert_eq!(session.visible, [0, 1, 3]);
    session.filters.cycle_tag_presence();
    session.filter(String::new());
    assert_eq!(session.visible, [0, 1]);
}

#[test]
fn nested_tag_edits_and_deletion_respect_preview() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _events) = OxyApp::open(Profile::under(dir.path()).paths()).unwrap();
    let root = app.tags.create_custom_tag(None, "Root").unwrap();
    let one = app.tags.custom_tag_delete_impact(root.id).unwrap();
    Write::NewTag(Some(root.id), "Leaf".into())
        .apply(&app, vec![])
        .unwrap();
    assert!(
        Write::Delete(root.clone(), one)
            .apply(&app, vec![])
            .is_err()
    );
    let tags = app.tags.custom_tags().unwrap();
    let leaf = tags
        .iter()
        .find(|tag| tag.parent_id == Some(root.id))
        .unwrap();
    Write::Rename(leaf.id, Some(root.id), "海".into())
        .apply(&app, vec![])
        .unwrap();
    assert!(
        app.tags
            .custom_tags()
            .unwrap()
            .iter()
            .any(|t| t.name == "海")
    );
    assert_eq!(ensure_path(&app, None, "root / 海").unwrap(), leaf.id);
    assert!(ensure_path(&app, None, "/ |").is_err());
    assert!(
        Write::Rename(root.id, Some(leaf.id), "Root".into())
            .apply(&app, vec![])
            .is_err()
    );
    Write::Rename(leaf.id, None, "海".into())
        .apply(&app, vec![])
        .unwrap();
    assert_eq!(
        app.tags
            .custom_tag_delete_impact(root.id)
            .unwrap()
            .tag_count,
        1
    );
    Write::Rename(leaf.id, Some(root.id), "海".into())
        .apply(&app, vec![])
        .unwrap();
    let two = app.tags.custom_tag_delete_impact(root.id).unwrap();
    assert_eq!(two.tag_count, 2);
    Write::Delete(root, two).apply(&app, vec![]).unwrap();
    assert!(app.tags.custom_tags().unwrap().is_empty());
    assert!(app.shutdown(Duration::from_secs(4)));
}
#[test]
fn writes_round_trip_and_removing_a_root_keeps_photos() {
    let temp = tempfile::tempdir().unwrap();
    let profile = Profile::under(temp.path());
    let photos = temp.path().join("photos");
    let other = temp.path().join("other");
    std::fs::create_dir(&photos).unwrap();
    std::fs::create_dir(&other).unwrap();
    let photos = photos.canonicalize().unwrap();
    let other = other.canonicalize().unwrap();
    let path = photos.join("test.jpg");
    image::RgbImage::new(16, 12).save(&path).unwrap();
    let original = std::fs::read(&path).unwrap();
    let (core, _events) = OxyApp::open(profile.paths()).unwrap();
    let patch = MetadataPatch {
        rating: Some(Some(4)),
        pick_label: Some(Some(PickLabel::Accepted)),
        color_label: Some(Some("Red".into())),
        title: Some(Some("海".into())),
        ..Default::default()
    };
    Write::Metadata(patch)
        .apply(&core, vec![path.clone()])
        .unwrap();
    core.library_service.add_root(&photos).unwrap();
    core.library_service.add_root(&other).unwrap();
    let roots = vec![other.clone(), photos.clone()];
    assert_eq!(
        Write::Reorder(roots.clone())
            .apply(&core, vec![])
            .unwrap()
            .roots,
        Some(roots)
    );
    Write::NewTag(None, "test".into())
        .apply(&core, vec![])
        .unwrap();
    let tag = core
        .tags
        .custom_tags()
        .unwrap()
        .into_iter()
        .find(|t| t.name == "test")
        .unwrap();
    Write::Tag(tag.id, true)
        .apply(&core, vec![path.clone()])
        .unwrap();
    assert!(core.shutdown(Duration::from_secs(5)));
    drop(core);
    let (core, _events) = OxyApp::open(profile.paths()).unwrap();
    let metadata = core
        .metadata_service
        .details(path.clone())
        .unwrap()
        .details
        .metadata;
    assert_eq!(metadata.rating, Some(4));
    assert_eq!(metadata.pick_label, Some(PickLabel::Accepted));
    assert_eq!(metadata.color_label.as_deref(), Some("Red"));
    assert_eq!(metadata.title.as_deref(), Some("海"));
    let assigned = || {
        core.tags
            .asset_tag_assignments_by_path(std::slice::from_ref(&path))
            .unwrap()[0]
            .assignments
            .iter()
            .any(|a| a.tag.id == tag.id)
    };
    assert!(assigned());
    Write::Tag(tag.id, false)
        .apply(&core, vec![path.clone()])
        .unwrap();
    assert!(!assigned());
    assert_eq!(
        Write::Remove(photos).apply(&core, vec![]).unwrap().roots,
        Some(vec![other])
    );
    assert!(core.shutdown(Duration::from_secs(5)));
    assert_eq!(std::fs::read(path).unwrap(), original);
}

#[test]
fn batch_patch_and_tag_preserve_unselected_files() {
    let temp = tempfile::tempdir().unwrap();
    let (core, _events) = OxyApp::open(Profile::under(temp.path()).paths()).unwrap();
    let paths: Vec<_> = (0..3)
        .map(|n| {
            let path = temp.path().join(format!("{n}.jpg"));
            image::RgbImage::new(16, 12).save(&path).unwrap();
            path.canonicalize().unwrap()
        })
        .collect();
    let selected = vec![paths[0].clone(), paths[2].clone()];
    Write::Metadata(MetadataPatch {
        rating: Some(Some(3)),
        ..Default::default()
    })
    .apply(&core, selected.clone())
    .unwrap();
    let tag = core.tags.create_custom_tag(None, "Batch").unwrap();
    let applied = Write::NewTag(None, "batch / 海岸".into())
        .apply(&core, selected.clone())
        .unwrap();
    let leaf = core
        .tags
        .custom_tags()
        .unwrap()
        .into_iter()
        .find(|t| t.parent_id == Some(tag.id))
        .unwrap();
    assert_eq!(applied.tag, Some(leaf.id));
    for path in &paths {
        let rated = core
            .metadata_service
            .details(path.clone())
            .unwrap()
            .details
            .metadata
            .rating
            == Some(3);
        assert_eq!(rated, selected.contains(path));
        let assigned = !core
            .tags
            .asset_tag_assignments_by_path(std::slice::from_ref(path))
            .unwrap()[0]
            .assignments
            .is_empty();
        assert_eq!(assigned, selected.contains(path));
    }
    assert!(core.shutdown(Duration::from_secs(5)));
}

#[test]
fn combined_filter_tracks_revisions_without_changing_selection() {
    let mut s = Session::default();
    s.selected = s.add(vec!["a.jpg".into(), "b.jpg".into(), "a.png".into()]);
    s.filters = Filters {
        videos_only: false,
        tag_presence: TagPresence::All,
        any: false,
        minimum: 3,
        picks: vec![PickLabel::Accepted, PickLabel::Pending],
        colors: vec!["Red", "Yellow"],
        tags: vec![7],
        extension: Some("jpg".into()),
    };
    s.filter("A".into());
    s.append(vec!["aa.jpg".into()]);
    for i in 0..s.len() {
        s.marks[i].tags.push(7);
        s.project(&MetadataProjection {
            path: s.path(i).to_owned(),
            source_revision: "source".into(),
            state_revision: 3,
            valid_at: 1,
            status: ResourceLoadStatus::Ready,
            rating: Some(5),
            color_label: Some("red".into()),
            pick_label: Some(PickLabel::Accepted),
            error: None,
        });
    }
    assert_eq!(s.visible, [0, 3]);
    let mut update = MetadataProjection {
        path: "a.jpg".into(),
        source_revision: "source".into(),
        state_revision: 2,
        valid_at: 1,
        status: ResourceLoadStatus::Ready,
        rating: None,
        color_label: None,
        pick_label: None,
        error: None,
    };
    s.project(&update);
    assert_eq!(s.visible, [0, 3]);
    update.state_revision = 4;
    s.project(&update);
    assert_eq!(s.visible, [3]);
    assert_eq!(s.selected, Some(0));
    s.marks[3].tags.clear();
    s.refresh_match(3);
    assert!(s.visible.is_empty());
}

#[test]
fn viewport_admission_precedes_thumbnails_and_is_not_repeated_by_warming() {
    let mut state = Management::default();
    let visible = [1, 3, 8];
    let (first, priority) = state.summary_batch(&visible, 0, false);
    assert_eq!(priority, MetadataRequestPriority::Visible);
    assert_eq!(first, BTreeSet::from(visible));
    let (next, priority) = state.summary_batch(&[8, 10], 4, true);
    assert_eq!(next, BTreeSet::from([10]));
    assert_eq!(priority, MetadataRequestPriority::Visible);
    let (background, priority) = state.summary_batch(&visible, 4, false);
    assert_eq!(background, BTreeSet::from([0, 2]));
    assert_eq!(priority, MetadataRequestPriority::Background);
    let (filtered, priority) = state.summary_batch(&visible, 11, true);
    assert_eq!(filtered, BTreeSet::from([4, 5, 6, 7, 9]));
    assert_eq!(priority, MetadataRequestPriority::Filter);
    assert_eq!(state.cursor, 11);
    state.reset();
    assert_eq!(state.summary_batch(&visible, 0, false).0, first);
}

#[test]
fn warm_tail_resumes_after_one_large_packet_without_repeating_visible_rows() {
    let mut state = Management::default();
    let (mut seen, _) = state.summary_batch(&[3, 6, 17, 40], 64, false);
    let (mut batch, priority) = state.summary_batch(&[], 64, false);
    assert_eq!(priority, MetadataRequestPriority::Background);
    assert!(batch.remove(&9)); // Retired or a video.
    state.defer_warm_tail(&mut batch, 1);
    assert_eq!(batch, [0].into());
    assert_eq!(state.cursor, 1);
    assert_eq!(state.ahead, [3, 6, 9, 17, 40].into());
    seen.extend(batch);

    // A newly visible photo can move ahead while the suffix waits.
    let (next, priority) = state.summary_batch(&[6, 11], state.cursor, false);
    assert_eq!(priority, MetadataRequestPriority::Visible);
    assert_eq!(next, [11].into());
    seen.extend(next);
    while state.cursor < 64 {
        let (batch, _) = state.summary_batch(&[], 64, false);
        assert!(batch.is_disjoint(&seen));
        seen.extend(batch);
    }
    assert_eq!(seen, (0..64).filter(|&i| i != 9).collect());
    assert!(state.ahead.is_empty());
}

#[test]
fn warm_tail_does_not_advance_a_restarted_scan_or_lose_an_edit() {
    let mut state = Management::default();
    let (mut batch, _) = state.summary_batch(&[], 64, false);
    state.apply_scans(
        &["folder".into()].into(),
        Some(Path::new("folder")),
        Some(17),
    );
    state.defer_warm_tail(&mut batch, 5);
    assert_eq!(batch, (0..5).collect());
    assert_eq!(state.cursor, 0);
    assert!(state.ahead.is_empty());
    assert_eq!(state.dirty, [17].into());
    assert_eq!(state.summary_batch(&[], 64, false).0, (0..32).collect());
}

#[test]
fn summary_retry_ahead_of_a_restarted_filter_is_read_once() {
    let mut state = Management {
        cursor: 96,
        retry: [70].into(),
        ..Default::default()
    };
    state.apply_scans(&["folder".into()].into(), Some(Path::new("folder")), None);
    let mut seen = BTreeSet::new();
    for cursor in [32, 64, 96] {
        let (mut requests, priority) = state.summary_batch(&[], 96, true);
        assert_eq!(state.tag_batch(&mut requests, None), requests);
        assert_eq!(priority, MetadataRequestPriority::Filter);
        assert_eq!(state.cursor, cursor);
        if cursor == 32 {
            assert!(requests.contains(&70));
        }
        assert!(seen.is_disjoint(&requests));
        seen.extend(requests);
    }
    assert_eq!(seen, (0..96).collect());
    assert!(state.ahead.is_empty() && state.retry.is_empty());
}

#[test]
fn summary_retry_claims_visible_rows_before_overflow_but_keeps_new_changes() {
    let mut state = Management {
        retry: (0..96).collect(),
        dirty: (0..96).collect(),
        ..Default::default()
    };
    let visible: Vec<_> = (64..96).collect();
    let (mut first, priority) = state.summary_batch(&visible, 96, true);
    assert_eq!(state.tag_batch(&mut first, None), first);
    assert_eq!(priority, MetadataRequestPriority::Visible);
    assert_eq!(first.len(), Management::TAG_BATCH);
    assert_eq!(first, (0..32).chain(64..96).collect());
    assert_eq!(state.retry, (32..64).collect());

    // A fresh failure and an edit can both arrive after this batch was sent.
    state.retry.insert(70);
    state.dirty.insert(71);
    let (mut next, priority) = state.summary_batch(&visible, 96, true);
    assert_eq!(priority, MetadataRequestPriority::Visible);
    assert_eq!(
        state.tag_batch(&mut next, None),
        (32..64).chain([70, 71]).collect()
    );
    assert_eq!(next, (32..64).chain([70]).collect());
    assert!(state.retry.is_empty() && state.dirty.is_empty());
}

#[test]
fn batch_refresh_leaves_the_selection_and_shared_event_thread_free() {
    check_edit_window(2);
}

#[test]
fn batch_refresh_allows_one_oversized_path_and_protects_the_selection() {
    check_edit_window(1);
}

#[test]
#[ignore = "writes two batches of isolated sidecars"]
fn batch_refresh_at_view_capacity() {
    check_edit_window(MARK_BATCH * 2);
}

fn check_edit_window(limit: usize) {
    use crate::app::services::Services;
    use std::time::Instant;

    let temp = tempfile::tempdir().unwrap();
    let (app, events) = OxyApp::open(Profile::under(temp.path()).paths()).unwrap();
    let app = Arc::new(app);
    let services = Services::start(Arc::clone(&app), events, async_channel::bounded(1).0).unwrap();
    let inbox = &services.inbox;
    let timeout = Duration::from_secs(10);
    let root = temp.path().canonicalize().unwrap();
    let paths: Vec<_> = (0..limit + 3)
        .map(|n| {
            let path = root.join(format!("{n:04}.jpg"));
            image::RgbImage::new(8, 8).save(&path).unwrap();
            path
        })
        .collect();
    let selected = paths.last().unwrap().clone();
    let mut edits = paths.clone();
    // A failure after the last good file must not strand any of the writes.
    edits.push(root.join("missing.jpg"));
    let window = if limit == 1 {
        EditRefreshWindow::with_byte_limit(&app.runtime, MARK_BATCH, 1)
    } else if limit == MARK_BATCH * 2 {
        services.edit_refreshes.clone()
    } else {
        EditRefreshWindow::new(&app.runtime, limit)
    };
    let started = Instant::now();
    let result = app
        .metadata_service
        .patch_in_view(
            edits,
            MetadataPatch {
                rating: Some(Some(4)),
                ..Default::default()
            },
            window,
            Some(selected.clone()),
        )
        .unwrap();
    let wait_for = |count| {
        let deadline = Instant::now() + timeout;
        loop {
            let n = inbox
                .pending
                .lock()
                .unwrap()
                .as_ref()
                .map_or(0, |c| c.projections.entries.len());
            if n >= count && !services.changes.is_empty() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "only {n} of {count} updates or no wake"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    wait_for(limit + 1);
    {
        let pending = inbox.pending.lock().unwrap();
        let marks = &pending.as_ref().unwrap().projections.entries;
        assert_eq!(marks.len(), limit + 1);
        assert!(marks[&selected].1.is_none());
        assert_eq!(marks[&selected].0.rating, Some(4));
        assert_eq!(marks.values().filter(|(_, r)| r.is_some()).count(), limit);
    }
    // The edit worker must not own the next path gate while waiting for
    // delivery. A new selection can load that file and publish through Core.
    let next = paths[limit].clone();
    services.changes.try_recv().unwrap();
    assert!(!inbox.defer_marks(Some(&selected)));
    // Change selection while the receiver is over budget. Keep all receipts
    // in the pending batch until the new foreground read wakes it.
    assert!(inbox.defer_marks(Some(&next)));
    let (tx, rx) = std::sync::mpsc::channel();
    let service = Arc::clone(&app.metadata_service);
    app.runtime
        .spawn_named("test-foreground".into(), move || {
            tx.send(service.details(next)).unwrap();
        })
        .unwrap();
    let details = rx.recv_timeout(timeout).unwrap().unwrap();
    assert_eq!(details.details.metadata.rating, Some(4));
    wait_for(limit + 2);
    assert!(!inbox.defer_marks(Some(&paths[limit])));
    assert!(matches!(
        result.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Empty)
    ));
    let mut delivered = BTreeSet::new();
    let deadline = Instant::now() + timeout;
    while delivered.len() < paths.len() {
        assert!(Instant::now() < deadline);
        if let Some(changes) = inbox.take(Some(&selected)) {
            for (path, (value, _)) in changes.projections.entries {
                assert_eq!(value.rating, Some(4));
                delivered.insert(path);
            }
        } else {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    assert_eq!(delivered, paths.into_iter().collect());
    assert!(result.recv_timeout(timeout).unwrap().is_err());
    println!(
        "paused_bulk={limit} delivered={} elapsed_ms={}",
        delivered.len(),
        started.elapsed().as_millis()
    );
    assert!(app.shutdown(timeout));
}
