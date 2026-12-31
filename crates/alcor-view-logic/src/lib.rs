//! The interface's logic that needs no GPUI: process rows and their grouping,
//! the process columns, display filtering, picking several rows, the
//! preference store, regional formats, sort keys, the history page's series,
//! the taskbar monitor's layout and where an update is announced.
//!
//! It lives outside the interface crate (`alcor`, `src-gpui`) so that a
//! change here, and its tests, compile in seconds instead of rebuilding the
//! whole interface. The interface keeps each module at its old path as a
//! re-export (`src-gpui/src/frontend/model.rs` and so on), so its callers
//! name the items as before. Nothing here may depend on GPUI; what needs it
//! stays in the interface.

pub mod catalog;
pub mod collation;
pub mod columns;
pub mod cores;
pub mod desk_blocks;
pub mod desk_spacing;
pub mod disk_health_sheet;
pub mod featured;
pub mod fonts;
pub mod gpu_usage;
pub mod heat;
pub mod held_order;
pub mod inspector;
pub mod model;
pub mod monitor_drop;
pub mod monitor_groups;
pub mod monitor_projection;
pub mod monitor_seams;
pub mod name_marks;
pub mod page;
pub mod prefs;
pub mod process_icon;
pub mod rate_scale;
pub mod reading_card;
pub mod reading_sets;
pub mod regional;
pub mod rules;
pub mod search_filter;
pub mod search_fold;
pub mod section_search;
pub mod selection;
pub mod sensor_gap;
pub mod side_nav;
pub mod signatures;
pub mod status;
pub mod taskbar_layout;
pub mod treemap;
pub mod type_ahead;
pub mod units;
pub mod update_notice;
pub mod value_format;
pub mod views;
pub mod visibility;
pub mod vitals;
