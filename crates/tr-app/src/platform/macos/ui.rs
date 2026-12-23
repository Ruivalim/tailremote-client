//! AppKit widgets: the window, the connection screen, the menu, and the
//! Objective-C object that receives button clicks and window notifications
//! and hands them to the app state in `super`.

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSAutoresizingMaskOptions, NSBackingStoreType, NSButton, NSControlStateValueOff,
    NSControlStateValueOn, NSFont, NSLayoutAttribute, NSMenu, NSMenuItem, NSStackView,
    NSStackViewGravity, NSTextField, NSUserInterfaceLayoutOrientation, NSView, NSWindow,
    NSWindowDelegate, NSWindowStyleMask,
};
use objc2_foundation::{
    NSNotification, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString,
};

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
        fn switch_display(&self, sender: &NSMenuItem) {
            super::on_switch_display(sender.tag());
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
        window.center();

        let content = window.contentView().expect("window has a content view");
        let bounds = content.bounds();
        let fill = NSAutoresizingMaskOptions::ViewWidthSizable
            | NSAutoresizingMaskOptions::ViewHeightSizable;

        let video_view = NSView::initWithFrame(NSView::alloc(mtm), bounds);
        video_view.setAutoresizingMask(fill);
        video_view.setHidden(true);
        content.addSubview(&video_view);

        let title = NSTextField::labelWithString(&ns("TailRemote"), mtm);
        title.setFont(Some(&NSFont::boldSystemFontOfSize(22.0)));

        let status =
            NSTextField::wrappingLabelWithString(&ns("Looking for hosts on the tailnet…"), mtm);
        status.setPreferredMaxLayoutWidth(420.0);

        let host_list = NSStackView::new(mtm);
        host_list.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        host_list.setAlignment(NSLayoutAttribute::CenterX);
        host_list.setSpacing(6.0);

        let rescan = unsafe {
            NSButton::buttonWithTitle_target_action(
                &ns("Scan again"),
                Some(target),
                Some(sel!(rescan:)),
                mtm,
            )
        };

        let url_field = NSTextField::textFieldWithString(&ns(""), mtm);
        url_field.setPlaceholderString(Some(&ns("host name or https://host.ts.net:7443")));
        url_field.setFrameSize(NSSize::new(300.0, 24.0));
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
        let width = unsafe {
            objc2_app_kit::NSLayoutConstraint::constraintWithItem_attribute_relatedBy_toItem_attribute_multiplier_constant(
                &url_field,
                NSLayoutAttribute::Width,
                objc2_app_kit::NSLayoutRelation::Equal,
                None,
                NSLayoutAttribute::NotAnAttribute,
                1.0,
                300.0,
            )
        };
        width.setActive(true);

        let capture_box = unsafe {
            NSButton::checkboxWithTitle_target_action(
                &ns("Send system shortcuts to the host (Cmd+Tab, Cmd+Space, Mission Control)"),
                Some(target),
                Some(sel!(toggleCapture:)),
                mtm,
            )
        };
        let hint = NSTextField::labelWithString(&ns(""), mtm);
        hint.setTextColor(Some(&objc2_app_kit::NSColor::secondaryLabelColor()));

        let picker = NSStackView::new(mtm);
        picker.setOrientation(NSUserInterfaceLayoutOrientation::Vertical);
        picker.setAlignment(NSLayoutAttribute::CenterX);
        picker.setSpacing(14.0);
        for v in [
            &*title as &NSView,
            &status,
            &host_list,
            &rescan,
            &row,
            &capture_box,
            &hint,
        ] {
            picker.addView_inGravity(v, NSStackViewGravity::Center);
        }
        picker.setFrame(bounds);
        picker.setAutoresizingMask(fill);
        content.addSubview(&picker);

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

    /// Replace the host buttons. Each button's tag is its index in `labels`.
    pub fn set_hosts(&self, mtm: MainThreadMarker, labels: &[String]) {
        for v in self.host_list.arrangedSubviews().iter() {
            self.host_list.removeArrangedSubview(&v);
            v.removeFromSuperview();
        }
        let target: &AnyObject = &self.controller;
        for (i, label) in labels.iter().enumerate() {
            let b = unsafe {
                NSButton::buttonWithTitle_target_action(
                    &ns(label),
                    Some(target),
                    Some(sel!(connectHost:)),
                    mtm,
                )
            };
            b.setTag(i as isize);
            self.host_list.addArrangedSubview(&b);
        }
    }

    pub fn show_video(&self, on: bool) {
        self.video_view.setHidden(!on);
        self.picker.setHidden(on);
        if on {
            // Out of the text field, so typing is not echoed into it.
            self.window.makeFirstResponder(Some(&self.video_view));
        }
    }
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
