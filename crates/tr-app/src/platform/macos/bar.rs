//! The session toolbar: a pill floating over the video with pin, displays,
//! stream mode and sound, and the small handle that brings it back once it
//! has hidden itself. When it shows is decided by `crate::reveal`.

use std::cell::{Cell, RefCell};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Sel};
use objc2::{MainThreadMarker, sel};
use objc2_app_kit::{
    NSAccessibility, NSButton, NSCellImagePosition, NSColor, NSFont, NSFontWeightMedium, NSImage,
    NSImageSymbolConfiguration, NSLayoutConstraint, NSStackView, NSTextField,
    NSUserInterfaceLayoutOrientation, NSView, NSVisualEffectBlendingMode, NSVisualEffectMaterial,
    NSVisualEffectState, NSVisualEffectView,
};
use objc2_foundation::{NSPoint, NSString};
use objc2_quartz_core::CALayer;

const BUTTON_HEIGHT: f64 = 30.0;
const PADDING: f64 = 5.0;
/// Up to this many displays get their own button; beyond it, only the menu.
const MAX_INLINE_DISPLAYS: usize = 4;

/// What the toolbar shows.
pub struct Model {
    pub pinned: bool,
    /// Index of the display being streamed.
    pub display: Option<usize>,
    pub data_saver: bool,
    pub sound: bool,
    /// The mouse is in game mode.
    pub game: bool,
    /// Shortcut for it, for the tooltip.
    pub game_shortcut: String,
    pub stats: bool,
}

/// Background of a button that is not under the pointer.
#[derive(Clone, Copy, PartialEq)]
enum Fill {
    Clear,
    Active,
    Pinned,
    Muted,
}

impl Fill {
    fn color(self) -> Retained<NSColor> {
        let (r, g, b, a) = match self {
            Fill::Clear => (0.0, 0.0, 0.0, 0.0),
            Fill::Active => (1.0, 1.0, 1.0, 0.16),
            Fill::Pinned => (0.23, 0.51, 0.96, 0.35),
            Fill::Muted => (0.94, 0.27, 0.27, 0.28),
        };
        NSColor::colorWithSRGBRed_green_blue_alpha(r, g, b, a)
    }
}

fn paint(layer: Option<Retained<CALayer>>, color: &NSColor) {
    if let Some(l) = layer {
        l.setBackgroundColor(Some(&color.CGColor()));
    }
}

/// An SF Symbol, or an empty image if this macOS lacks it.
pub fn symbol(name: &str, points: f64) -> Retained<NSImage> {
    let cfg = NSImageSymbolConfiguration::configurationWithPointSize_weight(points, unsafe {
        NSFontWeightMedium
    });
    NSImage::imageWithSystemSymbolName_accessibilityDescription(&NSString::from_str(name), None)
        .and_then(|i| i.imageWithSymbolConfiguration(&cfg))
        .unwrap_or_else(|| {
            log::warn!("no system symbol named {name}");
            NSImage::new()
        })
}

/// A button in front of its background. The background is a view of its own
/// because Auto Layout grows a button's frame by its symbol's alignment
/// margins, which differ from symbol to symbol.
struct Item {
    view: Retained<NSView>,
    button: Retained<NSButton>,
    width: Retained<NSLayoutConstraint>,
    fill: Cell<Fill>,
}

impl Item {
    fn new(mtm: MainThreadMarker, target: &AnyObject, action: Sel) -> Self {
        let button = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::new(),
                Some(target),
                Some(action),
                mtm,
            )
        };
        button.setBordered(false);
        button.setImageHugsTitle(true);
        button.setFont(Some(&NSFont::systemFontOfSize_weight(13.0, unsafe {
            NSFontWeightMedium
        })));
        button.setContentTintColor(Some(&NSColor::whiteColor()));
        // Clicking must not take the keyboard away from the video.
        button.setRefusesFirstResponder(true);
        let view = NSView::new(mtm);
        view.setWantsLayer(true);
        if let Some(l) = view.layer() {
            l.setCornerRadius(BUTTON_HEIGHT / 2.0);
        }
        view.addSubview(&button);
        button.setTranslatesAutoresizingMaskIntoConstraints(false);
        let width = view.widthAnchor().constraintEqualToConstant(BUTTON_HEIGHT);
        for c in [
            &width,
            &view.heightAnchor().constraintEqualToConstant(BUTTON_HEIGHT),
            &button
                .leadingAnchor()
                .constraintEqualToAnchor(&view.leadingAnchor()),
            &button
                .trailingAnchor()
                .constraintEqualToAnchor(&view.trailingAnchor()),
            &button
                .topAnchor()
                .constraintEqualToAnchor(&view.topAnchor()),
            &button
                .bottomAnchor()
                .constraintEqualToAnchor(&view.bottomAnchor()),
        ] {
            c.setActive(true);
        }
        Self {
            view,
            button,
            width,
            fill: Cell::new(Fill::Clear),
        }
    }

    /// `tip` is also what VoiceOver reads.
    fn set(&self, icon: &str, title: &str, tip: &str, fill: Fill) {
        let b = &self.button;
        b.setImage(Some(&symbol(icon, 13.0)));
        // A thin space keeps the title off the icon.
        let text = if title.is_empty() {
            String::new()
        } else {
            format!("\u{2009}{title}")
        };
        b.setTitle(&NSString::from_str(&text));
        b.setImagePosition(if title.is_empty() {
            NSCellImagePosition::ImageOnly
        } else {
            NSCellImagePosition::ImageLeading
        });
        b.setToolTip(Some(&NSString::from_str(tip)));
        b.setAccessibilityLabel(Some(&NSString::from_str(tip)));
        self.width.setConstant(if title.is_empty() {
            BUTTON_HEIGHT
        } else {
            b.intrinsicContentSize().width.ceil() + 22.0
        });
        self.fill.set(fill);
        paint(self.view.layer(), &fill.color());
    }

    fn hover(&self, on: bool) {
        let fill = match self.fill.get() {
            Fill::Clear if on => Fill::Active,
            f => f,
        };
        paint(self.view.layer(), &fill.color());
    }
}

/// A line of text over the top left corner of the picture. Never takes
/// clicks: the app handles the mouse before any view sees it.
pub struct Overlay {
    view: Retained<NSView>,
    label: Retained<NSTextField>,
}

impl Overlay {
    pub fn build(mtm: MainThreadMarker, content: &NSView) -> Self {
        let view = NSView::new(mtm);
        view.setWantsLayer(true);
        if let Some(l) = view.layer() {
            l.setCornerRadius(6.0);
        }
        paint(
            view.layer(),
            &NSColor::colorWithSRGBRed_green_blue_alpha(0.0, 0.0, 0.0, 0.6),
        );
        let label = NSTextField::labelWithString(&NSString::new(), mtm);
        // Digits of one width, or the text would tremble.
        label.setFont(Some(&NSFont::monospacedDigitSystemFontOfSize_weight(
            12.0,
            unsafe { NSFontWeightMedium },
        )));
        label.setTextColor(Some(&NSColor::whiteColor()));
        view.addSubview(&label);
        content.addSubview(&view);
        view.setTranslatesAutoresizingMaskIntoConstraints(false);
        label.setTranslatesAutoresizingMaskIntoConstraints(false);
        for c in [
            view.leadingAnchor()
                .constraintEqualToAnchor_constant(&content.leadingAnchor(), 10.0),
            view.topAnchor()
                .constraintEqualToAnchor_constant(&content.topAnchor(), 10.0),
            label
                .leadingAnchor()
                .constraintEqualToAnchor_constant(&view.leadingAnchor(), 8.0),
            label
                .trailingAnchor()
                .constraintEqualToAnchor_constant(&view.trailingAnchor(), -8.0),
            label
                .topAnchor()
                .constraintEqualToAnchor_constant(&view.topAnchor(), 4.0),
            label
                .bottomAnchor()
                .constraintEqualToAnchor_constant(&view.bottomAnchor(), -4.0),
        ] {
            c.setActive(true);
        }
        view.setHidden(true);
        Self { view, label }
    }

    pub fn show(&self, text: Option<&str>) {
        if let Some(t) = text {
            self.label.setStringValue(&NSString::from_str(t));
        }
        self.view.setHidden(text.is_none());
    }
}

fn contains(view: &NSView, window_point: NSPoint) -> bool {
    let p = view.convertPoint_fromView(window_point, None);
    let b = view.bounds().size;
    p.x >= 0.0 && p.y >= 0.0 && p.x < b.width && p.y < b.height
}

pub struct Bar {
    view: Retained<NSVisualEffectView>,
    handle: Retained<NSButton>,
    pin: Item,
    /// Holds the display buttons, the menu button and a divider; hidden
    /// when the host has a single display.
    display_group: Retained<NSStackView>,
    display_row: Retained<NSStackView>,
    displays: RefCell<Vec<(Item, String)>>,
    more: Item,
    quality: Item,
    sound: Item,
    game: Item,
    stats: Item,
}

impl Bar {
    /// Build it on top of `content`, hidden.
    pub fn build(mtm: MainThreadMarker, content: &NSView, target: &AnyObject) -> Self {
        let row = || {
            let s = NSStackView::new(mtm);
            s.setOrientation(NSUserInterfaceLayoutOrientation::Horizontal);
            s.setSpacing(3.0);
            s
        };
        let divider = || {
            let d = NSView::new(mtm);
            d.setWantsLayer(true);
            paint(
                d.layer(),
                &NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 0.18),
            );
            d.widthAnchor()
                .constraintEqualToConstant(1.0)
                .setActive(true);
            d.heightAnchor()
                .constraintEqualToConstant(16.0)
                .setActive(true);
            d
        };

        let pin = Item::new(mtm, target, sel!(togglePin:));
        let more = Item::new(mtm, target, sel!(showDisplayMenu:));
        let quality = Item::new(mtm, target, sel!(showQualityMenu:));
        let sound = Item::new(mtm, target, sel!(toggleSound:));
        let game = Item::new(mtm, target, sel!(toggleGame:));
        let stats = Item::new(mtm, target, sel!(toggleStats:));

        let display_row = row();
        let display_group = row();
        display_group.addArrangedSubview(&display_row);
        display_group.addArrangedSubview(&more.view);
        display_group.addArrangedSubview(&divider());

        let stack = row();
        stack.addArrangedSubview(&pin.view);
        stack.addArrangedSubview(&divider());
        stack.addArrangedSubview(&display_group);
        stack.addArrangedSubview(&quality.view);
        stack.addArrangedSubview(&sound.view);
        stack.addArrangedSubview(&game.view);
        stack.addArrangedSubview(&stats.view);

        let view = NSVisualEffectView::new(mtm);
        view.setMaterial(NSVisualEffectMaterial::HUDWindow);
        view.setBlendingMode(NSVisualEffectBlendingMode::WithinWindow);
        view.setState(NSVisualEffectState::Active);
        view.setWantsLayer(true);
        let border = NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 0.18);
        if let Some(l) = view.layer() {
            l.setCornerRadius(BUTTON_HEIGHT / 2.0 + PADDING);
            l.setMasksToBounds(true);
            l.setBorderWidth(1.0);
            l.setBorderColor(Some(&border.CGColor()));
        }
        view.addSubview(&stack);
        content.addSubview(&view);

        let handle = unsafe {
            NSButton::buttonWithTitle_target_action(
                &NSString::new(),
                Some(target),
                Some(sel!(revealBar:)),
                mtm,
            )
        };
        handle.setBordered(false);
        handle.setRefusesFirstResponder(true);
        let tip = NSString::from_str("Show controls");
        handle.setToolTip(Some(&tip));
        handle.setAccessibilityLabel(Some(&tip));
        handle.setWantsLayer(true);
        if let Some(l) = handle.layer() {
            l.setCornerRadius(6.0);
            l.setBorderWidth(1.0);
            l.setBorderColor(Some(&border.CGColor()));
        }
        paint(
            handle.layer(),
            &NSColor::colorWithSRGBRed_green_blue_alpha(0.07, 0.07, 0.09, 0.6),
        );
        let grip = NSView::new(mtm);
        grip.setWantsLayer(true);
        if let Some(l) = grip.layer() {
            l.setCornerRadius(1.5);
        }
        paint(
            grip.layer(),
            &NSColor::colorWithSRGBRed_green_blue_alpha(1.0, 1.0, 1.0, 0.88),
        );
        handle.addSubview(&grip);
        content.addSubview(&handle);

        for v in [&*view as &NSView, &stack, &handle, &grip] {
            v.setTranslatesAutoresizingMaskIntoConstraints(false);
        }
        for c in [
            view.centerXAnchor()
                .constraintEqualToAnchor(&content.centerXAnchor()),
            view.topAnchor()
                .constraintEqualToAnchor_constant(&content.topAnchor(), 10.0),
            stack
                .leadingAnchor()
                .constraintEqualToAnchor_constant(&view.leadingAnchor(), PADDING),
            stack
                .trailingAnchor()
                .constraintEqualToAnchor_constant(&view.trailingAnchor(), -PADDING),
            stack
                .topAnchor()
                .constraintEqualToAnchor_constant(&view.topAnchor(), PADDING),
            stack
                .bottomAnchor()
                .constraintEqualToAnchor_constant(&view.bottomAnchor(), -PADDING),
            handle
                .centerXAnchor()
                .constraintEqualToAnchor(&content.centerXAnchor()),
            handle
                .topAnchor()
                .constraintEqualToAnchor_constant(&content.topAnchor(), 5.0),
            handle.widthAnchor().constraintEqualToConstant(56.0),
            handle.heightAnchor().constraintEqualToConstant(12.0),
            grip.centerXAnchor()
                .constraintEqualToAnchor(&handle.centerXAnchor()),
            grip.centerYAnchor()
                .constraintEqualToAnchor(&handle.centerYAnchor()),
            grip.widthAnchor().constraintEqualToConstant(32.0),
            grip.heightAnchor().constraintEqualToConstant(3.0),
        ] {
            c.setActive(true);
        }
        view.setHidden(true);
        handle.setHidden(true);

        Self {
            view,
            handle,
            pin,
            display_group,
            display_row,
            displays: RefCell::new(Vec::new()),
            more,
            quality,
            sound,
            game,
            stats,
        }
    }

    /// One button per display of the host, `labels` being their tooltips.
    /// Each button's tag is the index.
    pub fn set_displays(&self, mtm: MainThreadMarker, target: &AnyObject, labels: &[String]) {
        for (item, _) in self.displays.take() {
            self.display_row.removeArrangedSubview(&item.view);
            item.view.removeFromSuperview();
        }
        self.display_group.setHidden(labels.len() < 2);
        if labels.len() > MAX_INLINE_DISPLAYS {
            return;
        }
        let items = labels.iter().enumerate().map(|(i, label)| {
            let item = Item::new(mtm, target, sel!(switchDisplay:));
            item.button.setTag(i as isize);
            self.display_row.addArrangedSubview(&item.view);
            (item, label.clone())
        });
        self.displays.replace(items.collect());
    }

    pub fn update(&self, m: &Model) {
        if m.pinned {
            self.pin
                .set("pin.fill", "", "Unpin toolbar (auto-hide)", Fill::Pinned);
        } else {
            self.pin
                .set("pin", "", "Pin toolbar (keep visible)", Fill::Clear);
        }
        for (i, (item, label)) in self.displays.borrow().iter().enumerate() {
            let on = m.display == Some(i);
            let fill = if on { Fill::Active } else { Fill::Clear };
            item.set("display", &(i + 1).to_string(), label, fill);
            item.button.setAlphaValue(if on { 1.0 } else { 0.7 });
        }
        self.more.set("chevron.down", "", "Displays", Fill::Clear);
        let quality = if m.data_saver {
            "Data Saver"
        } else {
            "Maxxing"
        };
        self.quality
            .set("slider.horizontal.3", quality, "Stream mode", Fill::Clear);
        if m.sound {
            self.sound
                .set("speaker.wave.2", "Sound", "Mute remote sound", Fill::Clear);
        } else {
            self.sound
                .set("speaker.slash", "Sound", "Unmute remote sound", Fill::Muted);
        }
        let on = |on| if on { Fill::Active } else { Fill::Clear };
        self.game.set(
            "cursorarrow.motionlines",
            "Game",
            &format!("Game mouse, for turning the camera ({})", m.game_shortcut),
            on(m.game),
        );
        self.stats.set(
            "speedometer",
            "FPS",
            "Show frames per second and ping",
            on(m.stats),
        );
    }

    /// The bar, or the handle in its place.
    pub fn show(&self, bar: bool) {
        self.view.setHidden(!bar);
        self.handle.setHidden(bar);
        self.hover(None);
    }

    /// Neither: not streaming.
    pub fn hide_all(&self) {
        self.view.setHidden(true);
        self.handle.setHidden(true);
    }

    /// Whether a point in window coordinates is on the bar or its handle,
    /// whichever is showing.
    pub fn hit(&self, p: NSPoint) -> bool {
        (!self.view.isHidden() && contains(&self.view, p))
            || (!self.handle.isHidden() && contains(&self.handle, p))
    }

    /// Highlight the button under the pointer, if any.
    pub fn hover(&self, p: Option<NSPoint>) {
        let on = |i: &Item| i.hover(p.is_some_and(|p| contains(&i.view, p)));
        [
            &self.pin,
            &self.more,
            &self.quality,
            &self.sound,
            &self.game,
            &self.stats,
        ]
        .into_iter()
        .for_each(on);
        self.displays.borrow().iter().for_each(|(i, _)| on(i));
    }

    /// Where the display menu opens from.
    pub fn display_button(&self) -> Retained<NSButton> {
        self.more.button.clone()
    }

    pub fn quality_button(&self) -> Retained<NSButton> {
        self.quality.button.clone()
    }
}
