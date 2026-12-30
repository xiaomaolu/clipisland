//! Authentic MIT-licensed Line vector icons from Kubai Icons
//! (<https://icons.kubai.design/>, <https://github.com/kubai087/kubai-icons>).
//!
//! Copyright (c) 2026 Kubai087 and the Kubai Icons contributors (MIT License).
//! Selected line icon paths also carry Lucide (ISC) / Feather (MIT) third-party notices;
//! see `README.md` for attribution.
//!
//! All paths use Kubai Icons' canonical 24x24 viewBox (weight 2.0) and are parsed into
//! structured geometry commands so Direct2D can compile and cache native `ID2D1PathGeometry`
//! objects with zero runtime SVG/DOM dependencies.

#![cfg_attr(not(windows), allow(dead_code))]

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerRole {
    /// Stroked closed contour (`k: "shell"`). May be filled for active/accented states
    /// (e.g., pinned pushpin, favorited star, or brand clasp).
    Shell,
    /// Stroked open or closed line (`k: "line"`).
    Line,
    /// Filled dot or accent mark (`k: "solid"`).
    Solid,
}

#[derive(Debug, Clone, Copy)]
pub struct IconLayer {
    pub role: LayerRole,
    pub key: &'static str,
    pub path: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KubaiIcon {
    /// Kubai Icons `clipboard`
    Clipboard,
    /// Kubai Icons `search`
    Search,
    /// Kubai Icons `x`
    Close,
    /// Kubai Icons `pause`
    Pause,
    /// Kubai Icons `play`
    Play,
    /// Kubai Icons `list-checks`
    ListChecks,
    /// Kubai Icons `settings`
    Settings,
    /// Kubai Icons `chevron-up`
    ChevronUp,
    /// Kubai Icons `chevron-down`
    ChevronDown,
    /// Kubai Icons `eye`
    Eye,
    /// Kubai Icons `pin`
    Pin,
    /// Kubai Icons `star`
    Star,
    /// Kubai Icons `trash`
    Trash,
    /// Kubai Icons `zoom-in`
    ZoomIn,
    /// Kubai Icons `zoom-out`
    ZoomOut,
    /// Kubai Icons `rotate-cw`
    RotateCw,
    /// Kubai Icons `lock`
    Lock,
    /// Kubai Icons `image`
    Image,
    /// Kubai Icons `link-2`
    Link,
    /// Kubai Icons `file-text`
    FileText,
    /// Kubai Icons `code`
    Code,
    /// Kubai Icons `braces`
    Braces,
    /// Kubai Icons `align-left`
    AlignLeft,
    /// Kubai Icons `layout-panel-top`
    LayoutPanelTop,
    /// Kubai Icons `keyboard`
    Keyboard,
    /// Kubai Icons `palette`
    Palette,
    /// Kubai Icons `hard-drive`
    HardDrive,
    /// Kubai Icons `shield-check`
    ShieldCheck,
    /// Kubai Icons `activity`
    Activity,
    /// Kubai Icons `cloud-download`
    CloudDownload,
    /// Kubai Icons `bell`
    Bell,
    /// Kubai Icons `inbox` (Top File Drop Shelf)
    Inbox,
    /// Kubai Icons `folder` (Desktop Smart Zones)
    Folder,
    /// Kubai Icons `calendar` (Local Timeline Calendar)
    Calendar,
}

impl KubaiIcon {
    #[allow(dead_code)]
    pub const ALL: [KubaiIcon; 34] = [
        KubaiIcon::Clipboard,
        KubaiIcon::Search,
        KubaiIcon::Close,
        KubaiIcon::Pause,
        KubaiIcon::Play,
        KubaiIcon::ListChecks,
        KubaiIcon::Settings,
        KubaiIcon::ChevronUp,
        KubaiIcon::ChevronDown,
        KubaiIcon::Eye,
        KubaiIcon::Pin,
        KubaiIcon::Star,
        KubaiIcon::Trash,
        KubaiIcon::ZoomIn,
        KubaiIcon::ZoomOut,
        KubaiIcon::RotateCw,
        KubaiIcon::Lock,
        KubaiIcon::Image,
        KubaiIcon::Link,
        KubaiIcon::FileText,
        KubaiIcon::Code,
        KubaiIcon::Braces,
        KubaiIcon::AlignLeft,
        KubaiIcon::LayoutPanelTop,
        KubaiIcon::Keyboard,
        KubaiIcon::Palette,
        KubaiIcon::HardDrive,
        KubaiIcon::ShieldCheck,
        KubaiIcon::Activity,
        KubaiIcon::CloudDownload,
        KubaiIcon::Bell,
        KubaiIcon::Inbox,
        KubaiIcon::Folder,
        KubaiIcon::Calendar,
    ];

    #[allow(dead_code)]
    pub const fn kubai_name(self) -> &'static str {
        match self {
            KubaiIcon::Clipboard => "clipboard",
            KubaiIcon::Search => "search",
            KubaiIcon::Close => "x",
            KubaiIcon::Pause => "pause",
            KubaiIcon::Play => "play",
            KubaiIcon::ListChecks => "list-checks",
            KubaiIcon::Settings => "settings",
            KubaiIcon::ChevronUp => "chevron-up",
            KubaiIcon::ChevronDown => "chevron-down",
            KubaiIcon::Eye => "eye",
            KubaiIcon::Pin => "pin",
            KubaiIcon::Star => "star",
            KubaiIcon::Trash => "trash",
            KubaiIcon::ZoomIn => "zoom-in",
            KubaiIcon::ZoomOut => "zoom-out",
            KubaiIcon::RotateCw => "rotate-cw",
            KubaiIcon::Lock => "lock",
            KubaiIcon::Image => "image",
            KubaiIcon::Link => "link-2",
            KubaiIcon::FileText => "file-text",
            KubaiIcon::Code => "code",
            KubaiIcon::Braces => "braces",
            KubaiIcon::AlignLeft => "align-left",
            KubaiIcon::LayoutPanelTop => "layout-panel-top",
            KubaiIcon::Keyboard => "keyboard",
            KubaiIcon::Palette => "palette",
            KubaiIcon::HardDrive => "hard-drive",
            KubaiIcon::ShieldCheck => "shield-check",
            KubaiIcon::Activity => "activity",
            KubaiIcon::CloudDownload => "cloud-download",
            KubaiIcon::Bell => "bell",
            KubaiIcon::Inbox => "inbox",
            KubaiIcon::Folder => "folder",
            KubaiIcon::Calendar => "calendar",
        }
    }

    pub const fn layers(self) -> &'static [IconLayer] {
        match self {
            KubaiIcon::Clipboard => &[
                IconLayer { role: LayerRole::Line, key: "board", path: "M15 4L16.75 4C17.612 4 18.439 4.342 19.048 4.952C19.658 5.561 20 6.388 20 7.25L20 18.75C20 19.612 19.658 20.439 19.048 21.048C18.439 21.658 17.612 22 16.75 22L7.25 22C6.388 22 5.561 21.658 4.952 21.048C4.342 20.439 4 19.612 4 18.75L4 7.25C4 6.388 4.342 5.561 4.952 4.952C5.561 4.342 6.388 4 7.25 4L9 4" },
                IconLayer { role: LayerRole::Shell, key: "clip", path: "M9 3.8C9 3.057 9 2.586 9.293 2.293C9.586 2 10.057 2 10.8 2L13.2 2C13.943 2 14.414 2 14.707 2.293C15 2.586 15 3.057 15 3.8L15 4.2C15 4.943 15 5.414 14.707 5.707C14.414 6 13.943 6 13.2 6L10.8 6C10.057 6 9.586 6 9.293 5.707C9 5.414 9 4.943 9 4.2Z" },
                IconLayer { role: LayerRole::Line, key: "l1", path: "M8 12L16 12" },
                IconLayer { role: LayerRole::Line, key: "l2", path: "M8 16L12.4 16" },
            ],
            KubaiIcon::Search => &[
                IconLayer { role: LayerRole::Shell, key: "lens", path: "M2.5 11A8.5 8.5 0 1 1 19.5 11A8.5 8.5 0 1 1 2.5 11Z" },
                IconLayer { role: LayerRole::Line, key: "handle", path: "M17.01 17.01L21 21" },
            ],
            KubaiIcon::Close => &[
                IconLayer { role: LayerRole::Line, key: "x", path: "M4 4L20 20M20 4L4 20" },
            ],
            KubaiIcon::Pause => &[
                IconLayer { role: LayerRole::Shell, key: "p1", path: "M4 5.5C4 4.85 4 4.025 4.513 3.513C5.025 3 5.85 3 6.5 3L6.5 3C7.15 3 7.975 3 8.487 3.513C9 4.025 9 4.85 9 5.5L9 18.5C9 19.15 9 19.975 8.487 20.487C7.975 21 7.15 21 6.5 21L6.5 21C5.85 21 5.025 21 4.513 20.487C4 19.975 4 19.15 4 18.5Z" },
                IconLayer { role: LayerRole::Shell, key: "p2", path: "M15 5.5C15 4.85 15 4.025 15.513 3.513C16.025 3 16.85 3 17.5 3L17.5 3C18.15 3 18.975 3 19.487 3.513C20 4.025 20 4.85 20 5.5L20 18.5C20 19.15 20 19.975 19.487 20.487C18.975 21 18.15 21 17.5 21L17.5 21C16.85 21 16.025 21 15.513 20.487C15 19.975 15 19.15 15 18.5Z" },
            ],
            KubaiIcon::Play => &[
                IconLayer { role: LayerRole::Shell, key: "tri", path: "M5 9.331C5 5.686 5 3.795 6.405 3.007C7.811 2.219 9.424 3.206 12.533 5.108L16.897 7.777C19.746 9.52 21.28 10.458 21.28 12C21.28 13.542 19.746 14.48 16.897 16.223L12.533 18.892C9.424 20.794 7.811 21.781 6.405 20.993C5 20.205 5 18.314 5 14.669Z" },
            ],
            KubaiIcon::ListChecks => &[
                IconLayer { role: LayerRole::Line, key: "c1", path: "M3 6.4L4.8 8.2L7.5 4.2" },
                IconLayer { role: LayerRole::Line, key: "c2", path: "M3 18.4L4.8 20.2L7.5 16.2" },
                IconLayer { role: LayerRole::Line, key: "l0", path: "M11 3L21 3" },
                IconLayer { role: LayerRole::Line, key: "l1", path: "M11 9L21 9" },
                IconLayer { role: LayerRole::Line, key: "l2", path: "M11 15L21 15" },
                IconLayer { role: LayerRole::Line, key: "l3", path: "M11 21L21 21" },
            ],
            KubaiIcon::Settings => &[
                IconLayer { role: LayerRole::Shell, key: "gear", path: "M9.191 5.218C9.063 5.271 8.933 5.146 8.981 5.016L9.716 3.034C9.819 2.758 9.954 2.394 10.237 2.197C10.52 2 10.909 2 11.203 2L12.797 2C13.091 2 13.48 2 13.763 2.197C14.046 2.394 14.181 2.758 14.284 3.034L15.019 5.016C15.067 5.146 14.937 5.271 14.809 5.218L14.809 5.218C14.681 5.165 14.678 4.985 14.804 4.927L16.725 4.045C16.992 3.923 17.346 3.761 17.685 3.822C18.025 3.883 18.3 4.157 18.507 4.365L19.635 5.493C19.843 5.7 20.117 5.975 20.178 6.315C20.239 6.654 20.077 7.008 19.955 7.275L19.073 9.196C19.015 9.322 18.835 9.319 18.782 9.191L18.782 9.191C18.729 9.063 18.854 8.933 18.984 8.981L20.966 9.716C21.242 9.819 21.606 9.954 21.803 10.237C22 10.52 22 10.909 22 11.203L22 12.797C22 13.091 22 13.48 21.803 13.763C21.606 14.046 21.242 14.181 20.966 14.284L18.984 15.019C18.854 15.067 18.729 14.937 18.782 14.809L18.782 14.809C18.835 14.681 19.015 14.678 19.073 14.804L19.955 16.725C20.077 16.992 20.239 17.346 20.178 17.685C20.117 18.025 19.843 18.3 19.635 18.507L18.507 19.635C18.3 19.843 18.025 20.117 17.685 20.178C17.346 20.239 16.992 20.077 16.725 19.955L14.804 19.073C14.678 19.015 14.681 18.835 14.809 18.782L14.809 18.782C14.937 18.729 15.067 18.854 15.019 18.984L14.284 20.966C14.181 21.242 14.046 21.606 13.763 21.803C13.48 22 13.091 22 12.797 22L11.203 22C10.909 22 10.52 22 10.237 21.803C9.954 21.606 9.819 21.242 9.716 20.966L8.981 18.984C8.933 18.854 9.063 18.729 9.191 18.782L9.191 18.782C9.319 18.835 9.322 19.015 9.196 19.073L7.275 19.955C7.008 20.077 6.654 20.239 6.315 20.178C5.975 20.117 5.7 19.843 5.493 19.635L4.365 18.507C4.157 18.3 3.883 18.025 3.822 17.685C3.761 17.346 3.923 16.992 4.045 16.725L4.927 14.804C4.985 14.678 5.165 14.681 5.218 14.809L5.218 14.809C5.271 14.937 5.146 15.067 5.016 15.019L3.034 14.284C2.758 14.181 2.394 14.046 2.197 13.763C2 13.48 2 13.091 2 12.797L2 11.203C2 10.909 2 10.52 2.197 10.237C2.394 9.954 2.758 9.819 3.034 9.716L5.016 8.981C5.146 8.933 5.271 9.063 5.218 9.191L5.218 9.191C5.165 9.319 4.985 9.322 4.927 9.196L4.045 7.275C3.923 7.008 3.761 6.654 3.822 6.315C3.883 5.975 4.157 5.7 4.365 5.493L5.493 4.365C5.7 4.157 5.975 3.883 6.315 3.822C6.654 3.761 7.008 3.923 7.275 4.045L9.196 4.927C9.322 4.985 9.319 5.165 9.191 5.218Z" },
                IconLayer { role: LayerRole::Shell, key: "hole", path: "M9.125 12A2.875 2.875 0 1 1 14.875 12A2.875 2.875 0 1 1 9.125 12Z" },
            ],
            KubaiIcon::ChevronUp => &[
                IconLayer { role: LayerRole::Line, key: "chev", path: "M20 16L12 8L4 16" },
            ],
            KubaiIcon::ChevronDown => &[
                IconLayer { role: LayerRole::Line, key: "chev", path: "M4 8L12 16L20 8" },
            ],
            KubaiIcon::Eye => &[
                IconLayer { role: LayerRole::Shell, key: "eye", path: "M2 12A10.522 10.522 0 0 1 22 12A10.522 10.522 0 0 1 2 12Z" },
                IconLayer { role: LayerRole::Line, key: "iris", path: "M9.75 12A2.25 2.25 0 1 1 14.25 12A2.25 2.25 0 1 1 9.75 12Z" },
            ],
            KubaiIcon::Pin => &[
                IconLayer { role: LayerRole::Line, key: "needle", path: "M12 17L12 22" },
                IconLayer { role: LayerRole::Shell, key: "head", path: "M7 4.25C7 3.321 7 2.732 7.366 2.366C7.732 2 8.321 2 9.25 2L14.75 2C15.679 2 16.268 2 16.634 2.366C17 2.732 17 3.321 17 4.25L17 5.65C17 6.207 17 6.561 16.78 6.78C16.561 7 16.207 7 15.65 7L15 7L15 11L19.65 14.72C19.871 14.897 20 15.165 20 15.448L20 15.448C20 16.305 19.305 17 18.448 17L5.552 17C4.695 17 4 16.305 4 15.448L4 15.448C4 15.165 4.129 14.897 4.35 14.72L9 11L9 7L8.35 7C7.793 7 7.439 7 7.22 6.78C7 6.561 7 6.207 7 5.65Z" },
            ],
            KubaiIcon::Star => &[
                IconLayer { role: LayerRole::Shell, key: "star", path: "M9.511 4.745C10.539 2.981 11.08 2.051 12 2.051C12.92 2.051 13.461 2.981 14.489 4.745L15.464 6.42C15.613 6.675 15.719 6.858 15.873 6.97C16.026 7.081 16.233 7.126 16.521 7.188L18.416 7.599C20.411 8.031 21.463 8.258 21.747 9.133C22.031 10.008 21.314 10.81 19.954 12.332L18.663 13.778C18.466 13.998 18.325 14.156 18.266 14.336C18.208 14.516 18.229 14.727 18.259 15.02L18.454 16.949C18.66 18.98 18.768 20.051 18.024 20.591C17.28 21.132 16.295 20.698 14.427 19.875L12.653 19.093C12.384 18.974 12.19 18.889 12 18.889C11.81 18.889 11.616 18.974 11.347 19.093L9.573 19.875C7.705 20.698 6.72 21.132 5.976 20.591C5.232 20.051 5.34 18.98 5.546 16.949L5.741 15.02C5.771 14.727 5.792 14.516 5.734 14.336C5.675 14.156 5.534 13.998 5.337 13.778L4.046 12.332C2.686 10.81 1.969 10.008 2.253 9.133C2.537 8.258 3.589 8.031 5.584 7.599L7.479 7.188C7.767 7.126 7.974 7.081 8.127 6.97C8.281 6.858 8.387 6.675 8.536 6.42Z" },
            ],
            KubaiIcon::Trash => &[
                IconLayer { role: LayerRole::Line, key: "can", path: "M5 9L5 19.5C5 20.163 5.263 20.799 5.732 21.268C6.201 21.737 6.837 22 7.5 22L16.5 22C17.163 22 17.799 21.737 18.268 21.268C18.737 20.799 19 20.163 19 19.5L19 9" },
                IconLayer { role: LayerRole::Line, key: "r1", path: "M10 12L10 18" },
                IconLayer { role: LayerRole::Line, key: "r2", path: "M14 12L14 18" },
                IconLayer { role: LayerRole::Line, key: "lid", path: "M9 5L9 3C9 2.735 9.105 2.48 9.293 2.293C9.48 2.105 9.735 2 10 2L14 2C14.265 2 14.52 2.105 14.707 2.293C14.895 2.48 15 2.735 15 3L15 5M4 5L20 5" },
            ],
            KubaiIcon::ZoomIn => &[
                IconLayer { role: LayerRole::Shell, key: "lens", path: "M2.5 11A8.5 8.5 0 1 1 19.5 11A8.5 8.5 0 1 1 2.5 11Z" },
                IconLayer { role: LayerRole::Line, key: "handle", path: "M17.01 17.01L21 21" },
                IconLayer { role: LayerRole::Line, key: "plus", path: "M11 6.5L11 15.5M6.5 11L15.5 11" },
            ],
            KubaiIcon::ZoomOut => &[
                IconLayer { role: LayerRole::Shell, key: "lens", path: "M2.5 11A8.5 8.5 0 1 1 19.5 11A8.5 8.5 0 1 1 2.5 11Z" },
                IconLayer { role: LayerRole::Line, key: "handle", path: "M17.01 17.01L21 21" },
                IconLayer { role: LayerRole::Line, key: "minus", path: "M6.5 11L15.5 11" },
            ],
            KubaiIcon::RotateCw => &[
                IconLayer { role: LayerRole::Line, key: "arc", path: "M19.516 9.966A8.25 8.25 0 1 1 16.482 5.992" },
                IconLayer { role: LayerRole::Line, key: "head", path: "M15.2 2.362L16.482 5.992L12.852 7.274" },
            ],
            KubaiIcon::Lock => &[
                IconLayer { role: LayerRole::Line, key: "shackle", path: "M8 9V6A4 4 0 0 1 16 6V9" },
                IconLayer { role: LayerRole::Shell, key: "body", path: "M4 14.85C4 12.435 4 10.904 4.952 9.952C5.904 9 7.435 9 9.85 9L14.15 9C16.565 9 18.096 9 19.048 9.952C20 10.904 20 12.435 20 14.85L20 16.15C20 18.565 20 20.096 19.048 21.048C18.096 22 16.565 22 14.15 22L9.85 22C7.435 22 5.904 22 4.952 21.048C4 20.096 4 18.565 4 16.15Z" },
                IconLayer { role: LayerRole::Line, key: "hole", path: "M12 13.9L12 17.175" },
            ],
            KubaiIcon::Image => &[
                IconLayer { role: LayerRole::Shell, key: "frame", path: "M2 9.85C2 7.435 2 5.904 2.952 4.952C3.904 4 5.435 4 7.85 4L16.15 4C18.565 4 20.096 4 21.048 4.952C22 5.904 22 7.435 22 9.85L22 14.15C22 16.565 22 18.096 21.048 19.048C20.096 20 18.565 20 16.15 20L7.85 20C5.435 20 3.904 20 2.952 19.048C2 18.096 2 16.565 2 14.15Z" },
                IconLayer { role: LayerRole::Line, key: "hill", path: "M6.589 20A12.8 12.8 0 0 1 22 13.641" },
                IconLayer { role: LayerRole::Solid, key: "sun", path: "M5.6 9.44A1.84 1.84 0 1 1 9.28 9.44A1.84 1.84 0 1 1 5.6 9.44Z" },
            ],
            KubaiIcon::Link => &[
                IconLayer { role: LayerRole::Line, key: "left", path: "M5.99 9.384L3.798 11.576A6.1 6.1 0 0 0 12.424 20.202L14.616 18.01" },
                IconLayer { role: LayerRole::Line, key: "right", path: "M9.384 5.99L11.576 3.798A6.1 6.1 0 0 1 20.202 12.424L18.01 14.616" },
                IconLayer { role: LayerRole::Line, key: "bar", path: "M8.464 15.536L15.536 8.464" },
            ],
            KubaiIcon::FileText => &[
                IconLayer { role: LayerRole::Shell, key: "page", path: "M4 7.85C4 5.435 4 3.904 4.952 2.952C5.904 2 7.435 2 9.85 2L14.15 2C16.565 2 18.096 2 19.048 2.952C20 3.904 20 5.435 20 7.85L20 16.15C20 18.565 20 20.096 19.048 21.048C18.096 22 16.565 22 14.15 22L9.85 22C7.435 22 5.904 22 4.952 21.048C4 20.096 4 18.565 4 16.15Z" },
                IconLayer { role: LayerRole::Line, key: "l1", path: "M8 8L16 8" },
                IconLayer { role: LayerRole::Line, key: "l2", path: "M8 12L16 12" },
                IconLayer { role: LayerRole::Line, key: "l3", path: "M8 16L12.4 16" },
            ],
            KubaiIcon::Code => &[
                IconLayer { role: LayerRole::Line, key: "left", path: "M7 6L2 12L7 18" },
                IconLayer { role: LayerRole::Line, key: "slash", path: "M13 3L11 21" },
                IconLayer { role: LayerRole::Line, key: "right", path: "M17 6L22 12L17 18" },
            ],
            KubaiIcon::Braces => &[
                IconLayer { role: LayerRole::Line, key: "left", path: "M10 3L9 3C8.204 3 7.441 3.316 6.879 3.879C6.316 4.441 6 5.204 6 6L6 9A3 3 0 0 1 3 12A3 3 0 0 1 6 15L6 18C6 18.796 6.316 19.559 6.879 20.121C7.441 20.684 8.204 21 9 21L10 21" },
                IconLayer { role: LayerRole::Line, key: "right", path: "M14 3L15 3C15.796 3 16.559 3.316 17.121 3.879C17.684 4.441 18 5.204 18 6L18 9A3 3 0 0 0 21 12A3 3 0 0 0 18 15L18 18C18 18.796 17.684 19.559 17.121 20.121C16.559 20.684 15.796 21 15 21L14 21" },
            ],
            KubaiIcon::AlignLeft => &[
                IconLayer { role: LayerRole::Line, key: "l0", path: "M3 3L21 3" },
                IconLayer { role: LayerRole::Line, key: "l1", path: "M3 9L13 9" },
                IconLayer { role: LayerRole::Line, key: "l2", path: "M3 15L21 15" },
                IconLayer { role: LayerRole::Line, key: "l3", path: "M3 21L13 21" },
            ],
            KubaiIcon::LayoutPanelTop => &[
                IconLayer { role: LayerRole::Shell, key: "t0", path: "M3 8.478C3 7.757 3 5.636 4.318 4.318C5.636 3 7.757 3 8.478 3L15.522 3C16.243 3 18.364 3 19.682 4.318C21 5.636 21 7.757 21 8.478L21 8.478C21 8.679 21 9.268 20.634 9.634C20.268 10 19.679 10 19.478 10L4.522 10C4.321 10 3.732 10 3.366 9.634C3 9.268 3 8.679 3 8.478Z" },
                IconLayer { role: LayerRole::Shell, key: "t1", path: "M3 15.522C3 15.321 3 14.732 3.366 14.366C3.732 14 4.321 14 4.522 14L7.75 14C8.679 14 9.268 14 9.634 14.366C10 14.732 10 15.321 10 16.25L10 19.478C10 19.679 10 20.268 9.634 20.634C9.268 21 8.679 21 8.478 21L8.478 21C7.757 21 5.636 21 4.318 19.682C3 18.364 3 16.243 3 15.522Z" },
                IconLayer { role: LayerRole::Shell, key: "t2", path: "M14 16.25C14 15.321 14 14.732 14.366 14.366C14.732 14 15.321 14 16.25 14L19.478 14C19.679 14 20.268 14 20.634 14.366C21 14.732 21 15.321 21 15.522L21 15.522C21 16.243 21 18.364 19.682 19.682C18.364 21 16.243 21 15.522 21L15.522 21C15.321 21 14.732 21 14.366 20.634C14 20.268 14 19.679 14 19.478Z" },
            ],
            KubaiIcon::Keyboard => &[
                IconLayer { role: LayerRole::Shell, key: "case", path: "M2 10.4C2 8.171 2 6.757 2.879 5.879C3.757 5 5.171 5 7.4 5L16.6 5C18.829 5 20.243 5 21.121 5.879C22 6.757 22 8.171 22 10.4L22 13.6C22 15.829 22 17.243 21.121 18.121C20.243 19 18.829 19 16.6 19L7.4 19C5.171 19 3.757 19 2.879 18.121C2 17.243 2 15.829 2 13.6Z" },
                IconLayer { role: LayerRole::Solid, key: "k0", path: "M5 9A1 1 0 1 1 7 9A1 1 0 1 1 5 9Z" },
                IconLayer { role: LayerRole::Solid, key: "k1", path: "M9 9A1 1 0 1 1 11 9A1 1 0 1 1 9 9Z" },
                IconLayer { role: LayerRole::Solid, key: "k2", path: "M13 9A1 1 0 1 1 15 9A1 1 0 1 1 13 9Z" },
                IconLayer { role: LayerRole::Solid, key: "k3", path: "M17 9A1 1 0 1 1 19 9A1 1 0 1 1 17 9Z" },
                IconLayer { role: LayerRole::Line, key: "space", path: "M7 15L17 15" },
            ],
            KubaiIcon::Palette => &[
                IconLayer { role: LayerRole::Shell, key: "board", path: "M14.419 21.703A10 10 0 1 1 21.703 14.419A5.356 5.356 0 0 0 14.419 21.703Z" },
                IconLayer { role: LayerRole::Solid, key: "p0", path: "M5.778 12.418A1.44 1.44 0 1 1 8.658 12.418A1.44 1.44 0 1 1 5.778 12.418Z" },
                IconLayer { role: LayerRole::Solid, key: "p1", path: "M7.807 8.068A1.44 1.44 0 1 1 10.687 8.068A1.44 1.44 0 1 1 7.807 8.068Z" },
                IconLayer { role: LayerRole::Solid, key: "p2", path: "M12.589 7.65A1.44 1.44 0 1 1 15.469 7.65A1.44 1.44 0 1 1 12.589 7.65Z" },
            ],
            KubaiIcon::HardDrive => &[
                IconLayer { role: LayerRole::Shell, key: "case", path: "M2 11.4C2 9.171 2 7.757 2.879 6.879C3.757 6 5.171 6 7.4 6L16.6 6C18.829 6 20.243 6 21.121 6.879C22 7.757 22 9.171 22 11.4L22 12.6C22 14.829 22 16.243 21.121 17.121C20.243 18 18.829 18 16.6 18L7.4 18C5.171 18 3.757 18 2.879 17.121C2 16.243 2 14.829 2 12.6Z" },
                IconLayer { role: LayerRole::Solid, key: "led", path: "M5.38 12A1.1199999999999999 1.1199999999999999 0 1 1 7.62 12A1.1199999999999999 1.1199999999999999 0 1 1 5.38 12Z" },
                IconLayer { role: LayerRole::Line, key: "bar", path: "M11 12L18 12" },
            ],
            KubaiIcon::ShieldCheck => &[
                IconLayer { role: LayerRole::Shell, key: "shield", path: "M4 5.25L4 5.25C4 3.455 5.455 2 7.25 2L16.75 2C17.612 2 18.439 2.342 19.048 2.952C19.658 3.561 20 4.388 20 5.25L20 12A10.25 10.25 0 0 1 12 22A10.25 10.25 0 0 1 4 12Z" },
                IconLayer { role: LayerRole::Line, key: "check", path: "M8.4 11.6L10.9 14.1L15.6 9.4" },
            ],
            KubaiIcon::Activity => &[
                IconLayer { role: LayerRole::Line, key: "pulse", path: "M2 12L6.5 12L9.25 4L14.75 20L17.5 12L22 12" },
            ],
            KubaiIcon::CloudDownload => &[
                IconLayer { role: LayerRole::Line, key: "cloud", path: "M5.226 15.6A6.425 6.425 0 1 1 15.296 8H16.5A4.625 4.625 0 0 1 18.951 16.547" },
                IconLayer { role: LayerRole::Line, key: "mark", path: "M12 14L12 20M8.8 16.8L12 20L15.2 16.8" },
            ],
            KubaiIcon::Bell => &[
                IconLayer { role: LayerRole::Shell, key: "body", path: "M6 8A6 6 0 0 1 18 8C18 15 21 17 21 17L3 17C3 17 6 15 6 8Z" },
                IconLayer { role: LayerRole::Line, key: "clapper", path: "M10.3 21A1.94 1.94 0 0 0 13.7 21" },
            ],
            KubaiIcon::Inbox => &[
                IconLayer { role: LayerRole::Shell, key: "tray", path: "M3 13L5.2 5.4C5.5 4.4 6.4 3.7 7.5 3.7L16.5 3.7C17.6 3.7 18.5 4.4 18.8 5.4L21 13L21 17.5C21 19.2 19.6 20.5 18 20.5L6 20.5C4.4 20.5 3 19.2 3 17.5Z" },
                IconLayer { role: LayerRole::Line, key: "divider", path: "M3 13L8.2 13L9.6 15.6C9.9 16.2 10.5 16.5 11.2 16.5L12.8 16.5C13.5 16.5 14.1 16.2 14.4 15.6L15.8 13L21 13" },
            ],
            KubaiIcon::Folder => &[
                IconLayer { role: LayerRole::Shell, key: "body", path: "M3 7C3 5.3 4.3 4 6 4L9.2 4C9.9 4 10.6 4.4 11 5L12 6.5C12.4 7.1 13.1 7.5 13.8 7.5L18 7.5C19.7 7.5 21 8.8 21 10.5L21 17C21 18.7 19.7 20 18 20L6 20C4.3 20 3 18.7 3 17Z" },
            ],
            KubaiIcon::Calendar => &[
                IconLayer { role: LayerRole::Shell, key: "frame", path: "M3 7.25C3 5.455 4.455 4 6.25 4L17.75 4C19.545 4 21 5.455 21 7.25L21 17.75C21 19.545 19.545 21 17.75 21L6.25 21C4.455 21 3 19.545 3 17.75Z" },
                IconLayer { role: LayerRole::Line, key: "pins", path: "M8 2L8 6M16 2L16 6M3 10L21 10" },
            ],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PathCmd {
    MoveTo(f32, f32),
    LineTo(f32, f32),
    CubicTo {
        c1x: f32,
        c1y: f32,
        c2x: f32,
        c2y: f32,
        x: f32,
        y: f32,
    },
    ArcTo {
        rx: f32,
        ry: f32,
        x_rot: f32,
        large_arc: bool,
        sweep: bool,
        x: f32,
        y: f32,
    },
    Close,
}

/// Parses an SVG path `d` string (`M/m`, `L/l`, `H/h`, `V/v`, `C/c`, `A/a`, `Z/z`)
/// into absolute geometry commands suitable for Direct2D `ID2D1GeometrySink`.
pub fn parse_svg_path(d: &str) -> Result<Vec<PathCmd>, String> {
    let bytes = d.as_bytes();
    let mut i = 0usize;
    let mut out = Vec::new();
    let mut cur_x = 0.0f32;
    let mut cur_y = 0.0f32;
    let mut start_x = 0.0f32;
    let mut start_y = 0.0f32;
    let mut cmd: Option<u8> = None;

    let skip_sep = |idx: &mut usize| {
        while *idx < bytes.len() && (bytes[*idx].is_ascii_whitespace() || bytes[*idx] == b',') {
            *idx += 1;
        }
    };

    let read_f32 = |idx: &mut usize| -> Result<f32, String> {
        skip_sep(idx);
        let start = *idx;
        if *idx < bytes.len() && (bytes[*idx] == b'+' || bytes[*idx] == b'-') {
            *idx += 1;
        }
        let mut saw_digit = false;
        while *idx < bytes.len() && bytes[*idx].is_ascii_digit() {
            saw_digit = true;
            *idx += 1;
        }
        if *idx < bytes.len() && bytes[*idx] == b'.' {
            *idx += 1;
            while *idx < bytes.len() && bytes[*idx].is_ascii_digit() {
                saw_digit = true;
                *idx += 1;
            }
        }
        if !saw_digit {
            return Err(format!("expected number at byte {start} in SVG path"));
        }
        if *idx < bytes.len() && (bytes[*idx] == b'e' || bytes[*idx] == b'E') {
            let exp_pos = *idx;
            *idx += 1;
            if *idx < bytes.len() && (bytes[*idx] == b'+' || bytes[*idx] == b'-') {
                *idx += 1;
            }
            let mut exp_digits = false;
            while *idx < bytes.len() && bytes[*idx].is_ascii_digit() {
                exp_digits = true;
                *idx += 1;
            }
            if !exp_digits {
                *idx = exp_pos;
            }
        }
        let slice = &d[start..*idx];
        slice
            .parse::<f32>()
            .map_err(|e| format!("invalid float `{slice}`: {e}"))
    };

    let read_flag = |idx: &mut usize| -> Result<bool, String> {
        skip_sep(idx);
        if *idx >= bytes.len() {
            return Err("unexpected end of SVG path reading arc flag".to_string());
        }
        let b = bytes[*idx];
        *idx += 1;
        match b {
            b'0' => Ok(false),
            b'1' => Ok(true),
            _ => Err(format!("invalid arc flag `{}`", b as char)),
        }
    };

    loop {
        skip_sep(&mut i);
        if i >= bytes.len() {
            break;
        }
        let b = bytes[i];
        if b.is_ascii_alphabetic() {
            cmd = Some(b);
            i += 1;
        }
        let Some(active) = cmd else {
            return Err(format!("missing SVG command at byte {i}"));
        };
        match active {
            b'M' | b'm' => {
                let x = read_f32(&mut i)?;
                let y = read_f32(&mut i)?;
                let (nx, ny) = if active == b'm' {
                    (cur_x + x, cur_y + y)
                } else {
                    (x, y)
                };
                cur_x = nx;
                cur_y = ny;
                start_x = nx;
                start_y = ny;
                out.push(PathCmd::MoveTo(nx, ny));
                // Subsequent coordinate pairs implicitly become LineTo.
                cmd = Some(if active == b'm' { b'l' } else { b'L' });
            }
            b'L' | b'l' => {
                let x = read_f32(&mut i)?;
                let y = read_f32(&mut i)?;
                let (nx, ny) = if active == b'l' {
                    (cur_x + x, cur_y + y)
                } else {
                    (x, y)
                };
                cur_x = nx;
                cur_y = ny;
                out.push(PathCmd::LineTo(nx, ny));
            }
            b'H' | b'h' => {
                let x = read_f32(&mut i)?;
                cur_x = if active == b'h' { cur_x + x } else { x };
                out.push(PathCmd::LineTo(cur_x, cur_y));
            }
            b'V' | b'v' => {
                let y = read_f32(&mut i)?;
                cur_y = if active == b'v' { cur_y + y } else { y };
                out.push(PathCmd::LineTo(cur_x, cur_y));
            }
            b'C' | b'c' => {
                let c1x = read_f32(&mut i)?;
                let c1y = read_f32(&mut i)?;
                let c2x = read_f32(&mut i)?;
                let c2y = read_f32(&mut i)?;
                let x = read_f32(&mut i)?;
                let y = read_f32(&mut i)?;
                let (c1x, c1y, c2x, c2y, nx, ny) = if active == b'c' {
                    (
                        cur_x + c1x,
                        cur_y + c1y,
                        cur_x + c2x,
                        cur_y + c2y,
                        cur_x + x,
                        cur_y + y,
                    )
                } else {
                    (c1x, c1y, c2x, c2y, x, y)
                };
                cur_x = nx;
                cur_y = ny;
                out.push(PathCmd::CubicTo {
                    c1x,
                    c1y,
                    c2x,
                    c2y,
                    x: nx,
                    y: ny,
                });
            }
            b'A' | b'a' => {
                let rx = read_f32(&mut i)?.abs();
                let ry = read_f32(&mut i)?.abs();
                let x_rot = read_f32(&mut i)?;
                let large_arc = read_flag(&mut i)?;
                let sweep = read_flag(&mut i)?;
                let x = read_f32(&mut i)?;
                let y = read_f32(&mut i)?;
                let (nx, ny) = if active == b'a' {
                    (cur_x + x, cur_y + y)
                } else {
                    (x, y)
                };
                cur_x = nx;
                cur_y = ny;
                out.push(PathCmd::ArcTo {
                    rx,
                    ry,
                    x_rot,
                    large_arc,
                    sweep,
                    x: nx,
                    y: ny,
                });
            }
            b'Z' | b'z' => {
                cur_x = start_x;
                cur_y = start_y;
                out.push(PathCmd::Close);
                cmd = None;
            }
            other => {
                return Err(format!("unsupported SVG path command `{}`", other as char));
            }
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_kubai_icons_parse_cleanly_within_viewbox() {
        for icon in KubaiIcon::ALL {
            let layers = icon.layers();
            assert!(!layers.is_empty(), "icon {:?} has no layers", icon);
            for layer in layers {
                let cmds = parse_svg_path(layer.path).unwrap_or_else(|e| {
                    panic!(
                        "failed to parse Kubai icon `{}` layer `{}`: {e}",
                        icon.kubai_name(),
                        layer.key
                    )
                });
                assert!(
                    !cmds.is_empty(),
                    "icon `{}` layer `{}` produced no commands",
                    icon.kubai_name(),
                    layer.key
                );
                assert!(
                    matches!(cmds[0], PathCmd::MoveTo(_, _)),
                    "icon `{}` layer `{}` must start with MoveTo",
                    icon.kubai_name(),
                    layer.key
                );
                for cmd in cmds {
                    match cmd {
                        PathCmd::MoveTo(x, y) | PathCmd::LineTo(x, y) => {
                            assert!(x.is_finite() && y.is_finite());
                            assert!((-1.0..=25.0).contains(&x) && (-1.0..=25.0).contains(&y));
                        }
                        PathCmd::CubicTo {
                            c1x,
                            c1y,
                            c2x,
                            c2y,
                            x,
                            y,
                        } => {
                            for v in [c1x, c1y, c2x, c2y, x, y] {
                                assert!(v.is_finite());
                                assert!((-2.0..=26.0).contains(&v));
                            }
                        }
                        PathCmd::ArcTo { rx, ry, x, y, .. } => {
                            assert!(rx > 0.0 && ry > 0.0 && rx.is_finite() && ry.is_finite());
                            assert!((-1.0..=25.0).contains(&x) && (-1.0..=25.0).contains(&y));
                        }
                        PathCmd::Close => {}
                    }
                }
            }
        }
    }

    #[test]
    fn multi_subpath_icons_produce_multiple_moves() {
        for icon in [
            KubaiIcon::Close,
            KubaiIcon::Trash,
            KubaiIcon::ZoomIn,
            KubaiIcon::CloudDownload,
        ] {
            let total_moves: usize = icon
                .layers()
                .iter()
                .map(|l| {
                    parse_svg_path(l.path)
                        .unwrap()
                        .iter()
                        .filter(|c| matches!(c, PathCmd::MoveTo(_, _)))
                        .count()
                })
                .sum();
            assert!(
                total_moves >= 2,
                "expected multi-subpath icon `{}` to have >=2 MoveTo commands, got {}",
                icon.kubai_name(),
                total_moves
            );
        }
    }

    #[test]
    fn lock_shackle_resolves_vertical_and_arc_commands() {
        let shackle = &KubaiIcon::Lock.layers()[0];
        let cmds = parse_svg_path(shackle.path).unwrap();
        assert_eq!(cmds[0], PathCmd::MoveTo(8.0, 9.0));
        assert_eq!(cmds[1], PathCmd::LineTo(8.0, 6.0));
        assert_eq!(
            cmds[2],
            PathCmd::ArcTo {
                rx: 4.0,
                ry: 4.0,
                x_rot: 0.0,
                large_arc: false,
                sweep: true,
                x: 16.0,
                y: 6.0,
            }
        );
        assert_eq!(cmds[3], PathCmd::LineTo(16.0, 9.0));
    }
}
