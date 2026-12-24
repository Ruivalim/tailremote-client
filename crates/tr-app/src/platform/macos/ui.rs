//! AppKit widgets: the window, the connection screen, the menu, and the
//! Objective-C object that receives button clicks and window notifications
//! and hands them to the app state in `super`.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSAccessibility, NSAppearance, NSAppearanceCustomization, NSAppearanceNameDarkAqua,
    NSApplication, NSApplicationDelegate, NSAutoresizingMaskOptions, NSBackingStoreType, NSButton,
    NSCellImagePosition, NSColor, NSControlStateValueOff, NSControlStateValueOn, NSFont,
    NSFontWeightSemibold, NSImageView, NSLayoutAttribute, NSLayoutConstraintOrientation,
    NSLayoutPriorityRequired, NSLineBreakMode, NSMenu, NSMenuItem, NSStackView, NSStackViewGravity,
    NSTextField, NSUserInterfaceLayoutOrientation, NSView, NSWindow, NSWindowDelegate,
    NSWindowStyleMask,
};
use objc2_foundation::{
    NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
};

use super::bar::{Bar, Overlay, symbol};
use crate::hosts::Pick;

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "TailRemoteController"]
    pub struct Controller;

    impl Controller {
        #[unsafe(method(connectHost:))]
        fn connect_host(&self, sender: &NSButton) {
            super::on_pick_host(sender.tag());
        }

        #[unsafe(method(connectTyped:))]
        fn connect_typed(&self, _sender: &AnyObject) {
            super::on_connect_typed();
        }

        #[unsafe(method(switchDisplay:))]
        fn switch_display(&self, sender: &AnyObject) {
            // A menu item or a toolbar button; both have a tag.
            super::on_switch_display(unsafe { msg_send![sender, tag] });
        }

        #[unsafe(method(togglePin:))]
        fn toggle_pin(&self, _sender: &AnyObject) {
            super::on_toggle_pin();
        }

        #[unsafe(method(revealBar:))]
        fn reveal_bar(&self, _sender: &AnyObject) {
            super::on_reveal_bar();
        }

        #[unsafe(method(showDisplayMenu:))]
        fn show_display_menu(&self, _sender: &AnyObject) {
            super::on_show_display_menu();
        }

        #[unsafe(method(showQualityMenu:))]
        fn show_quality_menu(&self, _sender: &AnyObject) {
            super::on_show_quality_menu();
        }

        #[unsafe(method(setQuality:))]
        fn set_quality(&self, sender: &NSMenuItem) {
            super::on_set_data_saver(sender.tag() == DATA_SAVER_TAG);
        }

        #[unsafe(method(toggleSound:))]
        fn toggle_sound(&self, _sender: &AnyObject) {
            super::on_toggle_sound();
        }

        #[unsafe(method(toggleGame:))]
        fn toggle_game(&self, _sender: &AnyObject) {
            super::on_toggle_game();
        }

        #[unsafe(method(toggleStats:))]
        fn toggle_stats(&self, _sender: &AnyObject) {
            super::on_toggle_stats();
        }

        #[unsafe(method(rescan:))]
        fn rescan(&self, _sender: &AnyObject) {
            super::on_rescan();
        }

        #[unsafe(method(toggleCapture:))]
        fn toggle_capture(&self, sender: &NSButton) {
            super::on_toggle_capture(sender.state() == NSControlStateValueOn);
        }

        #[unsafe(method(quit:))]
        fn quit(&self, _sender: &AnyObject) {
            super::on_quit();
        }
    }

    unsafe impl NSObjectProtocol for Controller {}

    unsafe impl NSApplicationDelegate for Controller {
        #[unsafe(method(applicationWillTerminate:))]
        fn application_will_terminate(&self, _n: &NSNotification) {
            super::on_will_terminate();
        }
    }

    unsafe impl NSWindowDelegate for Controller {
        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, _n: &NSNotification) {
            super::on_quit();
        }

        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _n: &NSNotification) {
            super::on_focus_lost();
        }
    }
);

impl Controller {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

/// Tag of the Data Saver item in the stream mode menu; Maxxing has 0.
const DATA_SAVER_TAG: isize = 1;
/// Width of the connection screen's column.
const COLUMN: f64 = 420.0;

fn ns(s: &str) -> Retained<NSString> {
    NSString::from_str(s)
}

/// Every widget the app touches after building.
pub struct Ui {
    pub window: Retained<NSWindow>,
    pub controller: Retained<Controller>,
    /// Hosts the video layer; fills the window.
    pub video_view: Retained<NSView>,
    pub picker: Retained<NSStackView>,
    pub status: Retained<NSTextField>,
    pub host_list: Retained<NSStackView>,
    pub url_field: Retained<NSTextField>,
    pub capture_box: Retained<NSButton>,
    pub hint: Retained<NSTextField>,
    /// Toolbar over the video.
    pub bar: Bar,
    /// Numbers and short notices over the video.
    pub overlay: Overlay,
}

impl Ui {
    pub fn build(mtm: MainThreadMarker) -> Self {
        let controller = Controller::new(mtm);
        let target: &AnyObject = &controller;

        let rect = NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(960.0, 600.0));
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::Resizable;
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(mtm),
                rect,
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { window.setReleasedWhenClosed(false) };
        window.setTitle(&ns("TailRemote"));
        window.setAcceptsMouseMovedEvents(true);
        window.setDelegate(Some(ProtocolObject::from_ref(&*controller)));
        window.setContentMinSize(NSSize::new(480.0, 320.0));
        // The app is dark throughout: it is mostly a frame around a picture.
        window.setAppearance(
            NSAppearance::appearanceNamed(unsafe { NSAppearanceNameDarkAqua }).as_deref(),
        );
        window.center();

        let content = window.contentView().expect("window has a content view");
        let bounds = content.bounds();
        let fill = NSAutoresizingMaskOptions::ViewWidthSizable
            | NSAutoresizingMaskOptions::ViewHeightSizable;

        let video_view = NSView::initWithFrame(NSView::alloc(mtm), bounds);
        video_view.setAutoresizingMask(fill);
        video_view.setHidden(true);
        content.addSubview(&video_view);

        let icon = NSImageView::new(mtm);
        icon.setImage(super::app_icon().as_deref());
        fix_size(&icon, Some(72.0), Some(72.0));

        let title = NSTextField::labelWithString(&ns("TailRemote"), mtm);
        title.setFont(Some(&NSFont::boldSystemFontOfSize(22.0)));

        let status =
            NSTextField::wrappingLabelWithString(&ns("Looking for hosts on the tailnet…"), mtm);
        status.setPreferredMaxLayoutWidth(COLUMN - 40.0);
        status.setTextColor(Some(&NSColor::secondaryLabelColor()));

        let host_list = NSStackView::new(mtm);
        host_list.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        host_list.setAlignment(NSLayoutAttribute::CenterX);
        host_list.setSpacing(6.0);
        // Stay as tall as the rows; a tall window would stretch it.
        host_list.setHuggingPriority_forOrientation(
            NSLayoutPriorityRequired,
            NSLayoutConstraintOrientation::Vertical,
        );

        let rescan = unsafe {
            NSButton::buttonWithTitle_target_action(&ns(""), Some(target), Some(sel!(rescan:)), mtm)
        };
        rescan.setImage(Some(&symbol("arrow.clockwise", 12.0)));
        rescan.setImagePosition(NSCellImagePosition::ImageOnly);
        rescan.setBordered(false);
        rescan.setToolTip(Some(&ns("Scan again")));
        rescan.setAccessibilityLabel(Some(&ns("Scan again")));
        let status_row = NSStackView::new(mtm);
        status_row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        status_row.addArrangedSubview(&status);
        status_row.addArrangedSubview(&rescan);

        let url_field = NSTextField::textFieldWithString(&ns(""), mtm);
        url_field.setPlaceholderString(Some(&ns("host name or https://host.ts.net:7443")));
        unsafe {
            url_field.setTarget(Some(target));
            url_field.setAction(Some(sel!(connectTyped:)));
        }
        let connect = unsafe {
            NSButton::buttonWithTitle_target_action(
                &ns("Connect"),
                Some(target),
                Some(sel!(connectTyped:)),
                mtm,
            )
        };
        let row = NSStackView::new(mtm);
        row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
        row.addArrangedSubview(&url_field);
        row.addArrangedSubview(&connect);
        fix_size(&row, Some(COLUMN), None);

        let capture_box = unsafe {
            NSButton::checkboxWithTitle_target_action(
                &ns("Send Cmd+Tab, Cmd+Space and Mission Control to the host"),
                Some(target),
                Some(sel!(toggleCapture:)),
                mtm,
            )
        };
        let hint = NSTextField::labelWithString(&ns(""), mtm);
        hint.setTextColor(Some(&NSColor::tertiaryLabelColor()));

        let picker = NSStackView::new(mtm);
        picker.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        picker.setAlignment(NSLayoutAttribute::CenterX);
        picker.setSpacing(14.0);
        for v in [
            &*icon as &NSView,
            &title,
            &status_row,
            &host_list,
            &row,
            &capture_box,
            &hint,
        ] {
            picker.addView_inGravity(v, NSStackViewGravity::Center);
        }
        picker.setFrame(bounds);
        picker.setAutoresizingMask(fill);
        picker.setCustomSpacing_afterView(6.0, &title);
        picker.setCustomSpacing_afterView(22.0, &host_list);
        content.addSubview(&picker);

        // Last, so it floats over the video.
        let bar = Bar::build(mtm, &content, target);
        let overlay = Overlay::build(mtm, &content);

        Self {
            window,
            controller,
            video_view,
            picker,
            status,
            host_list,
            url_field,
            capture_box,
            hint,
            bar,
            overlay,
        }
    }

    pub fn set_status(&self, text: &str) {
        self.status.setStringValue(&ns(text));
    }

    pub fn set_capture(&self, on: bool) {
        self.capture_box.setState(if on {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
    }

    pub fn set_hint(&self, text: &str) {
        self.hint.setStringValue(&ns(text));
    }

    pub fn set_url(&self, text: &str) {
        self.url_field.setStringValue(&ns(text));
    }

    pub fn typed_url(&self) -> String {
        self.url_field.stringValue().to_string()
    }

    /// Replace the host rows. Each row's tag is its index in `picks`.
    pub fn set_hosts(&self, mtm: MainThreadMarker, picks: &[Pick]) {
        for v in self.host_list.arrangedSubviews().iter() {
            self.host_list.removeArrangedSubview(&v);
            v.removeFromSuperview();
        }
        for (i, pick) in picks.iter().enumerate() {
            let b = host_row(mtm, &self.controller, pick);
            b.setTag(i as isize);
            self.host_list.addArrangedSubview(&b);
        }
    }

    pub fn show_video(&self, on: bool) {
        self.video_view.setHidden(!on);
        self.picker.setHidden(on);
        if !on {
            self.bar.hide_all();
            self.overlay.show(None);
        }
        if on {
            // Out of the text field, so typing is not echoed into it.
            self.window.makeFirstResponder(Some(&self.video_view));
        }
    }
}

fn fix_size(v: &NSView, width: Option<f64>, height: Option<f64>) {
    if let Some(w) = width {
        v.widthAnchor().constraintEqualToConstant(w).setActive(true);
    }
    if let Some(h) = height {
        v.heightAnchor()
            .constraintEqualToConstant(h)
            .setActive(true);
    }
}

/// A clickable card: monitor icon, name over details, and a mark on the one
/// used last.
fn host_row(mtm: MainThreadMarker, target: &AnyObject, pick: &Pick) -> Retained<NSButton> {
    let b = unsafe {
        NSButton::buttonWithTitle_target_action(
            &ns(""),
            Some(target),
            Some(sel!(connectHost:)),
            mtm,
        )
    };
    b.setBordered(false);
    b.setWantsLayer(true);
    if let Some(l) = b.layer() {
        l.setCornerRadius(10.0);
        l.setBackgroundColor(Some(
            &NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 0.07).CGColor(),
        ));
    }
    fix_size(&b, Some(COLUMN), Some(54.0));

    let icon = NSImageView::new(mtm);
    icon.setImage(Some(&symbol("display", 20.0)));
    icon.setContentTintColor(Some(&NSColor::secondaryLabelColor()));
    fix_size(&icon, Some(28.0), None);

    let title = NSTextField::labelWithString(&ns(&pick.title), mtm);
    title.setFont(Some(&NSFont::systemFontOfSize_weight(13.0, unsafe {
        NSFontWeightSemibold
    })));
    title.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    // Long monitor names give way instead of pushing the row wider.
    title.setContentCompressionResistancePriority_forOrientation(
        250.0,
        NSLayoutConstraintOrientation::Horizontal,
    );
    let text = NSStackView::new(mtm);
    text.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
    text.setAlignment(NSLayoutAttribute::Leading);
    text.setSpacing(2.0);
    text.addArrangedSubview(&title);
    if !pick.detail.is_empty() {
        let detail = NSTextField::labelWithString(&ns(&pick.detail), mtm);
        detail.setFont(Some(&NSFont::systemFontOfSize(11.0)));
        detail.setTextColor(Some(&NSColor::secondaryLabelColor()));
        text.addArrangedSubview(&detail);
    }

    let row = NSStackView::new(mtm);
    row.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
    row.setSpacing(12.0);
    row.addView_inGravity(&icon, NSStackViewGravity::Leading);
    row.addView_inGravity(&text, NSStackViewGravity::Leading);
    let mut spoken = pick.title.clone();
    if !pick.detail.is_empty() {
        spoken = format!("{spoken}, {}", pick.detail);
    }
    if pick.last {
        let last = NSTextField::labelWithString(&ns("Last used"), mtm);
        last.setFont(Some(&NSFont::systemFontOfSize(11.0)));
        last.setTextColor(Some(&NSColor::controlAccentColor()));
        row.addView_inGravity(&last, NSStackViewGravity::Trailing);
        spoken.push_str(", last used");
    }
    b.setAccessibilityLabel(Some(&ns(&spoken)));
    row.setTranslatesAutoresizingMaskIntoConstraints(false);
    b.addSubview(&row);
    for c in [
        row.leadingAnchor()
            .constraintEqualToAnchor_constant(&b.leadingAnchor(), 14.0),
        row.trailingAnchor()
            .constraintEqualToAnchor_constant(&b.trailingAnchor(), -14.0),
        row.centerYAnchor()
            .constraintEqualToAnchor(&b.centerYAnchor()),
    ] {
        c.setActive(true);
    }
    b
}

/// The stream mode menu of the toolbar, with the current mode checked.
pub fn quality_menu(
    mtm: MainThreadMarker,
    controller: &Controller,
    data_saver: bool,
) -> Retained<NSMenu> {
    let menu = NSMenu::new(mtm);
    for (tag, title) in [
        (0, "Maxxing (best picture and frame rate)"),
        (DATA_SAVER_TAG, "Data Saver (30 fps, 3 Mbps)"),
    ] {
        let it = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &ns(title),
                Some(sel!(setQuality:)),
                &ns(""),
            )
        };
        unsafe { it.setTarget(Some(controller)) };
        it.setTag(tag);
        if data_saver == (tag == DATA_SAVER_TAG) {
            it.setState(NSControlStateValueOn);
        }
        menu.addItem(&it);
    }
    menu
}

/// Minimal menu bar: Quit (Cmd+Q), an Edit menu so copy and paste work in
/// the URL field, and a Display menu (returned) to switch screens while
/// connected.
pub fn install_menu(
    mtm: MainThreadMarker,
    app: &NSApplication,
    controller: &Controller,
) -> Retained<NSMenu> {
    let item = |title: &str, action: Option<objc2::runtime::Sel>, key: &str| unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &ns(title),
            action,
            &ns(key),
        )
    };
    let bar = NSMenu::new(mtm);

    let app_menu = NSMenu::new(mtm);
    let quit = item("Quit TailRemote", Some(sel!(quit:)), "q");
    unsafe { quit.setTarget(Some(controller)) };
    app_menu.addItem(&quit);
    let app_item = item("", None, "");
    app_item.setSubmenu(Some(&app_menu));
    bar.addItem(&app_item);

    let edit = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns("Edit"));
    for (t, a, k) in [
        ("Cut", sel!(cut:), "x"),
        ("Copy", sel!(copy:), "c"),
        ("Paste", sel!(paste:), "v"),
        ("Select All", sel!(selectAll:), "a"),
    ] {
        edit.addItem(&item(t, Some(a), k));
    }
    let edit_item = item("Edit", None, "");
    edit_item.setSubmenu(Some(&edit));
    bar.addItem(&edit_item);

    let display = NSMenu::initWithTitle(NSMenu::alloc(mtm), &ns("Display"));
    let display_item = item("Display", None, "");
    display_item.setSubmenu(Some(&display));
    bar.addItem(&display_item);

    app.setMainMenu(Some(&bar));
    display
}

/// Replace the Display menu's items; `current` gets a check mark. Items have
/// no key equivalents: while connected every key belongs to the host.
pub fn fill_display_menu(
    mtm: MainThreadMarker,
    menu: &NSMenu,
    controller: &Controller,
    labels: &[String],
    current: Option<usize>,
) {
    menu.removeAllItems();
    if labels.is_empty() {
        let none = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &ns("Not connected"),
                None,
                &ns(""),
            )
        };
        none.setEnabled(false);
        menu.addItem(&none);
        return;
    }
    for (i, label) in labels.iter().enumerate() {
        let it = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                NSMenuItem::alloc(mtm),
                &ns(label),
                Some(sel!(switchDisplay:)),
                &ns(""),
            )
        };
        unsafe { it.setTarget(Some(controller)) };
        it.setTag(i as isize);
        if current == Some(i) {
            it.setState(NSControlStateValueOn);
        }
        menu.addItem(&it);
    }
}
