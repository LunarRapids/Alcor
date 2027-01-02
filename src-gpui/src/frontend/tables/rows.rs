//! The rows a table shows: built from the sample, held in their places under
//! the pointer, and marked with their notes and pins.
use super::*;

/// The note and pin of the row marked `key`.
pub(super) fn row_mark(marks: &Value, key: &str) -> (Option<String>, bool) {
    (
        marks[key]["note"].as_str().map(str::to_owned),
        boolean(&marks[key], "pinned"),
    )
}
/// The icon a row shows: a WebView's host application's, else its own.
/// The interface's preference: whether the pointer over the process list
/// holds its order (on unless turned off).
pub(in crate::frontend) const HOLD_ORDER: &str = "holdOrderOnHover";
impl Desktop {
    /// Whether the process list holds its order: the pointer is over it (as
    /// `HOLD_ORDER` allows), or a menu or dialog is open. Its rows keep their
    /// places while samples arrive and groups fold or unfold, until neither holds.
    pub(in crate::frontend) fn holds_order(&self) -> bool {
        (self.table_chrome.pointer_in_table && self.hover_holds_order())
            || self.overlay.modal.is_some()
            || self.overlay.popup.is_some()
    }
    /// Whether the pointer over the process list holds its order (`HOLD_ORDER`).
    pub(in crate::frontend) fn hover_holds_order(&self) -> bool {
        self.prefs.get(HOLD_ORDER, true)
    }
    /// The pointer has left the list: the process list sorts again, unless a
    /// menu or dialog still holds it.
    pub(in crate::frontend) fn pointer_left_table(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.table_chrome.pointer_in_table = false;
        self.table_chrome.tips.dismiss(window, cx);
        if self.nav.page == Page::Processes && !self.holds_order() {
            self.rebuild_rows(false, cx);
        }
    }
    pub(in crate::frontend) fn rebuild_rows(&mut self, hold: bool, cx: &mut Context<Self>) {
        self.rebuild_rows_prepared(hold, None, cx);
    }

    /// Skip rebuilding the process table while the main window is hidden, minimized,
    /// or completely occluded behind another window, unless order-holding,
    /// multi-select, details pane, or a window pick needs it.
    pub(in crate::frontend) fn defer_process_rows(&self, window: &Window) -> bool {
        let hidden_or_minimized = !window.is_visible()
            || self
                .host
                .get_window("main")
                .is_some_and(|w| w.is_minimized().unwrap_or(false));
        let occluded = !self.options.test
            && !window.is_window_active()
            && self
                .host
                .hwnd()
                .is_some_and(crate::activation::is_main_fully_occluded);
        self.options.fixture.is_none()
            && self.snapshot.is_some()
            && ((self.hidden_since.is_some() && hidden_or_minimized) || occluded)
            && !self.holds_order()
            && !self.picking()
            && (self.process_focus().is_none() || !self.details_shown())
            && self.process.pending_window_pick.is_none()
    }

    pub(in crate::frontend) fn resume_process_rows(&mut self, cx: &mut Context<Self>) {
        if self.options.fixture.is_none()
            && self
                .snapshot
                .as_deref()
                .is_some_and(|s| s.processes.is_empty())
        {
            return;
        }
        if std::mem::take(&mut self.process.rows_deferred) && self.nav.page == Page::Processes {
            if let Some(snap) = self.snapshot.as_deref()
                && !snap.leaks.is_empty()
            {
                self.process.leaks = Arc::new(super::super::leaks::LeakAnnotations::compute(
                    snap,
                    &self.leak_filter(),
                ));
            }
            self.refresh_width_rows(Some(WIDTH_ROWS_EVERY), cx);
            self.rebuild_rows(self.holds_order(), cx);
            cx.notify();
        }
    }

    pub(in crate::frontend) fn rebuild_rows_prepared(
        &mut self,
        hold: bool,
        prepared: Option<model::ProcessListing>,
        cx: &mut Context<Self>,
    ) {
        let started = Instant::now();
        self.process.rows_deferred = false;
        let mut rows = if self.nav.page == Page::Processes {
            let listing = if let Some(listing) = prepared {
                listing
            } else if let Some(snapshot) = self.snapshot.as_ref() {
                let users = self.user_groups();
                let featured = self.featured_filter();
                let type_grouping = self.type_grouping();
                let filtering = self.process.filter_muted || self.process.filter_blocked;
                let empty_folds = HashSet::new();
                model::process_listing(
                    snapshot,
                    model::ProcessOptions {
                        mode: self.process.view,
                        query: &self.process.query,
                        sort: self.process.sorts.processes.0,
                        descending: self.process.sorts.processes.1,
                        expanded: &self.process.expanded,
                        tree_expanded: &self.process.tree_expanded,
                        sections: if filtering {
                            &empty_folds
                        } else {
                            &self.process.sections
                        },
                        hosted: &self.hosted_services(),
                        visibility: self.visibility_rules(Page::Processes).as_ref(),
                        featured: featured.as_ref(),
                        type_grouping,
                        users: users.as_ref(),
                        user_folds: if filtering {
                            &empty_folds
                        } else {
                            &self.process.user_folds
                        },
                        open: filtering && self.process.view == ProcessView::Tree,
                    },
                )
            } else {
                model::ProcessListing::default()
            };
            self.process.app_counts = listing.app_counts;
            listing.rows
        } else {
            let page = self.nav.page;
            let spec = self.list_spec(page);
            match page {
                Page::Network => {
                    let (source, owners) = self.connection_source();
                    lists::list_rows(
                        &spec,
                        lists::ListSource::Connections(
                            source.as_deref().map(Vec::as_slice).unwrap_or(&[]),
                        ),
                        &owners,
                    )
                }
                Page::Services => lists::list_rows(
                    &spec,
                    lists::ListSource::Services(
                        self.net_lists
                            .services
                            .as_deref()
                            .map(Vec::as_slice)
                            .unwrap_or(&[]),
                    ),
                    &HashMap::new(),
                ),
                Page::Startup => lists::list_rows(
                    &spec,
                    lists::ListSource::Startup(
                        self.net_lists
                            .startup
                            .as_deref()
                            .map(Vec::as_slice)
                            .unwrap_or(&[]),
                    ),
                    &HashMap::new(),
                ),
                _ => Vec::new(),
            }
        };
        // The other lists come with their marks, pinned rows first.
        if self.nav.page == Page::Processes {
            if self.process.filter_muted || self.process.filter_blocked {
                let want_muted = self.process.filter_muted;
                let want_blocked = self.process.filter_blocked;
                let mut filtered = Vec::with_capacity(rows.len());
                let mut pending_user: Option<Row> = None;
                let mut pending_section: Option<Row> = None;
                for mut row in rows {
                    if row.user.is_some() {
                        pending_user = Some(row);
                        pending_section = None;
                        continue;
                    }
                    if row.section.is_some() {
                        pending_section = Some(row);
                        continue;
                    }
                    let matches_muted = !want_muted || self.row_is_muted(&row);
                    let matches_blocked = !want_blocked || self.row_is_net_blocked(&row);
                    if matches_muted && matches_blocked {
                        if let Some(u) = pending_user.take() {
                            filtered.push(u);
                        }
                        if let Some(sec) = pending_section.take() {
                            filtered.push(sec);
                        }
                        if self.process.view == ProcessView::Tree {
                            row.depth = 0;
                        }
                        filtered.push(row);
                    }
                }
                let mut f_entries = 0usize;
                let mut f_procs = 0usize;
                for r in &filtered {
                    if r.user.is_none() && r.section.is_none() {
                        f_entries += 1;
                        f_procs += r
                            .members()
                            .len()
                            .max(usize::from(r.primary_process().is_some()));
                    }
                }
                self.process.app_counts = model::AppCounts {
                    entries: f_entries,
                    processes: f_procs,
                };
                rows = filtered;
            }
            self.mark_rows(&mut rows);
            // A search, a fold or another order leaves the measured list as
            // it is; another view or grouping builds it again.
            self.refresh_width_rows(None, cx);
        }
        if hold && self.nav.page == Page::Processes {
            let fresh: Vec<String> = rows.iter().map(|r| r.key.clone()).collect();
            rows = Row::keep_places(&self.process.rows, rows);
            self.table_chrome.held_order = !rows.iter().map(|r| &r.key).eq(fresh.iter());
        } else {
            self.table_chrome.held_order = false;
        }
        let rows = Arc::new(rows);
        self.install_rows(rows.clone(), cx);
        if self.nav.page == Page::Network {
            self.keep_connection_rows(rows);
        }
        super::trace_work(
            "rows",
            Some(&format!("{} {}", self.nav.page, self.process.rows.len())),
            started,
        );
        let elapsed = started.elapsed().as_micros() as u64;
        self.work.rows_us += elapsed;
        self.work.rows_max_us = self.work.rows_max_us.max(elapsed);
        self.work.row_builds += 1;
    }
    /// Gives process rows the note and pin of their row marks.
    fn mark_rows(&self, rows: &mut [Row]) {
        let marks = self.marks();
        for row in rows {
            if let Some(key) = &row.mark_key {
                (row.note, row.pinned) = row_mark(&marks, key);
            }
        }
    }
    /// Shows `rows` on the current page's table.
    pub(in crate::frontend) fn install_rows(
        &mut self,
        rows: Arc<Vec<Row>>,
        cx: &mut Context<Self>,
    ) {
        self.process.rows_epoch = self.process.rows_epoch.wrapping_add(1);
        if rows.len() != self.process.rows.len() {
            self.table_chrome
                .list
                .reset_with_uniform_height(rows.len(), px(ROW_HEIGHT));
        }
        let previous_rows = std::mem::replace(&mut self.process.rows, rows);
        // Rows picked together that no longer show drop out of the picks.
        self.follow_picks();
        self.configure_table(cx);
        let mut detached_rows = Vec::new();
        let active_page = self.nav.page;
        for (table_page, (state, _)) in &self.table_chrome.tables {
            if *table_page != active_page {
                let released = state.update(cx, |state, _| state.delegate_mut().release_detached());
                if let Some(released) = released {
                    detached_rows.push(released);
                }
            }
        }
        // Retain old rows until delegates release them, then reclaim the value trees off-thread.
        if !previous_rows.is_empty() || !detached_rows.is_empty() {
            cx.background_executor()
                .spawn(async move {
                    drop(previous_rows);
                    drop(detached_rows);
                })
                .detach();
        }
    }
    pub(in crate::frontend) fn marks(&self) -> Value {
        self.marks_of(self.nav.page)
    }
    /// A page's row marks, under the interface's preference.
    pub(in crate::frontend) fn marks_of(&self, page: Page) -> Value {
        self.prefs.get(
            &format!(
                "rowMarks.{}",
                if page == Page::Network {
                    "connections"
                } else {
                    page.as_str()
                }
            ),
            json!({}),
        )
    }
    pub(in crate::frontend) fn set_mark(
        &mut self,
        key: &str,
        field: &str,
        value: Value,
        cx: &mut Context<Self>,
    ) {
        let mut marks = self.marks();
        if !marks[key].is_object() {
            marks[key] = json!({});
        }
        marks[key][field] = value;
        self.prefs.set(
            &format!(
                "rowMarks.{}",
                if self.nav.page == Page::Network {
                    "connections"
                } else {
                    self.nav.page.as_str()
                }
            ),
            marks,
        );
        self.rebuild_rows(false, cx);
    }
    /// The running process `pid` in the latest snapshot.
    pub(in crate::frontend) fn process(&self, pid: u32) -> Option<&alcor_core::ProcessRow> {
        self.snapshot
            .as_ref()?
            .processes
            .iter()
            .find(|process| process.pid == pid)
    }
    /// Display names of the services running in each process, by PID.
    pub(in crate::frontend) fn hosted_services(&self) -> Arc<HashMap<u64, Vec<String>>> {
        self.net_lists
            .services
            .as_ref()
            .map(|services| Arc::clone(&services.hosted))
            .unwrap_or_default()
    }
}
