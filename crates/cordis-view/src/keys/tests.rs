use super::*;

const META: OptionAsMeta = OptionAsMeta::BOTH;

fn event(stroke: Stroke<'_>, option: OptionAsMeta) -> KeyEvent {
    match input(stroke, option) {
        Some(Input::Key(event)) => event,
        other => panic!("{other:?}"),
    }
}

fn key(stroke: Stroke<'_>) -> (Key, Modifiers) {
    let event = event(stroke, META);
    (event.key, event.modifiers)
}

fn char(text: &str) -> Key {
    Key::Char(single(text).unwrap_or_else(|| panic!("{text:?}")))
}

#[test]
fn a_latch_holds_its_modifier_for_a_typed_letter() {
    let typed = latched(Input::typed("c", Modifiers::NONE), Modifiers::control());
    assert_eq!(typed, Input::chord(Key::Char('c'), Modifiers::control()));
    let arrow = Input::chord(Key::Left, Modifiers::shift());
    let held = latched(arrow, Modifiers::alt());
    let both = Modifiers { shift: true, alt: true, control: false };
    assert_eq!(held, Input::chord(Key::Left, both));
    // Composed text is not a key: it goes as it came.
    let text = Input::typed("日本", Modifiers::NONE);
    assert_eq!(latched(text.clone(), Modifiers::control()), text);
}

#[test]
fn a_release_or_a_modifier_does_not_spend_a_latch() {
    assert!(spends_latch(&Input::character('c')));
    assert!(spends_latch(&Input::Text("日本".into())));
    let up = KeyEvent::new(Key::Char('c'), Modifiers::NONE).with_action(KeyAction::Release);
    assert!(!spends_latch(&Input::Key(up)));
    assert!(!spends_latch(&Input::chord(Key::Shift, Modifiers::shift())));
}

#[test]
fn typed_text_is_what_the_layout_produced() {
    let stroke = Stroke { key: "a", key_char: Some("A"), shift: true, ..Default::default() };
    let typed = event(stroke, META);
    assert_eq!(typed.key, char("A"));
    assert_eq!(typed.unshifted, Some('a'));
    assert!(typed.consumed.shift, "Shift made the capital");
    let stroke = Stroke { key: "space", key_char: Some(" "), ..Default::default() };
    assert_eq!(key(stroke).0, char(" "));
}

#[test]
fn a_control_chord_is_the_base_letter() {
    let stroke = Stroke { key: "c", key_char: Some("\u{3}"), control: true, ..Default::default() };
    let (press, modifiers) = key(stroke);
    assert_eq!(press, char("c"));
    assert!(modifiers.control);
}

#[test]
fn option_as_meta_is_the_key_with_alt() {
    let stroke = Stroke { key: "b", key_char: Some("∫"), alt: true, ..Default::default() };
    let (press, modifiers) = key(stroke);
    assert_eq!(press, char("b"));
    assert!(modifiers.alt);
}

/// Meta with Shift keeps the capital: GPUI names the key `a` and holds
/// Shift, and Option+Shift+A is ESC A, not ESC a.
#[test]
fn meta_with_shift_is_the_capital() {
    let stroke =
        Stroke { key: "a", key_char: Some("Å"), alt: true, shift: true, ..Default::default() };
    let meta = event(stroke, META);
    assert_eq!(meta.key, char("A"));
    assert!(meta.modifiers.alt && meta.modifiers.shift);
    assert!(meta.consumed.shift);
    let encoded = Input::Key(meta).encode(Default::default());
    assert_eq!(encoded, b"\x1bA");
}

/// Option that is not Meta types the layout's character: German Option+L
/// is `@`. The key is left to the input method, which delivers it as text
/// and composes a dead key with the next.
#[test]
fn option_that_is_not_meta_types_the_layouts_character() {
    let at = Stroke { key: "l", key_char: Some("@"), alt: true, ..Default::default() };
    assert_eq!(input(at, OptionAsMeta::NEITHER), None);
    let bracket = Stroke { key: "5", key_char: Some("["), alt: true, ..Default::default() };
    assert_eq!(input(bracket, OptionAsMeta::NEITHER), None);
    // Named keys keep Alt: Option+Left is still a word left.
    let left = Stroke { key: "left", alt: true, ..Default::default() };
    assert!(event(left, OptionAsMeta::NEITHER).modifiers.alt);
    // A control chord drops the Option that is not Meta.
    let chord = Stroke { key: "c", alt: true, control: true, ..Default::default() };
    let chord = event(chord, OptionAsMeta::NEITHER);
    assert!(chord.modifiers.control && !chord.modifiers.alt);
}

/// Left or right: each side is Meta or not as the host said, and a side
/// nobody reported counts as Meta when either is.
#[test]
fn each_option_key_is_meta_as_its_side_says() {
    let left_only = OptionAsMeta { left: true, right: false };
    let stroke = |left_alt, right_alt| Stroke {
        key: "l",
        key_char: Some("@"),
        alt: true,
        left_alt,
        right_alt,
        ..Default::default()
    };
    assert_eq!(event(stroke(true, false), left_only).key, char("l"));
    assert_eq!(input(stroke(false, true), left_only), None);
    assert_eq!(event(stroke(false, false), left_only).key, char("l"));
    let right_only = OptionAsMeta { left: false, right: true };
    assert_eq!(input(stroke(true, false), right_only), None);
    assert_eq!(event(stroke(false, true), right_only).key, char("l"));
}

#[test]
fn named_keys_keep_their_modifiers() {
    let stroke = Stroke { key: "left", shift: true, ..Default::default() };
    assert_eq!(key(stroke), (Key::Left, Modifiers { shift: true, ..Default::default() }));
    assert_eq!(key(Stroke { key: "f12", ..Default::default() }).0, Key::Function(12));
    assert_eq!(key(Stroke { key: "enter", ..Default::default() }).0, Key::Enter);
}

#[test]
fn a_key_coming_up_is_a_release() {
    let stroke =
        Stroke { key: "a", key_char: Some("a"), action: KeyAction::Release, ..Default::default() };
    assert_eq!(event(stroke, META).action, KeyAction::Release);
    let held = Stroke { key: "up", action: KeyAction::Repeat, ..Default::default() };
    assert_eq!(event(held, META).action, KeyAction::Repeat);
}

#[test]
fn command_belongs_to_the_application() {
    let stroke = Stroke { key: "c", key_char: Some("c"), platform: true, ..Default::default() };
    assert!(input(stroke, META).is_none());
}

#[test]
fn a_nameless_key_without_text_is_dropped() {
    assert!(input(Stroke { key: "f99", ..Default::default() }, META).is_none());
    assert!(input(Stroke { key: "capslock", ..Default::default() }, META).is_none());
}

#[test]
fn composed_text_longer_than_a_character_passes() {
    let stroke = Stroke { key: "e", key_char: Some("é"), ..Default::default() };
    assert_eq!(key(stroke).0, char("é"));
    // A grapheme of several scalars is the text itself, not a key.
    let stroke = Stroke { key: "1", key_char: Some("👍🏽"), ..Default::default() };
    assert_eq!(input(stroke, META), Some(Input::Text("👍🏽".into())));
}

#[test]
fn a_modifier_going_down_or_up_is_its_own_key() {
    let shift = Modifiers::shift();
    let pressed = modifier_keys(Modifiers::NONE, shift);
    assert_eq!(pressed, [Input::chord(Key::Shift, shift)]);
    let released = modifier_keys(shift, Modifiers::NONE);
    let up = KeyEvent::new(Key::Shift, Modifiers::NONE).with_action(KeyAction::Release);
    assert_eq!(released, [Input::Key(up)]);
    assert!(modifier_keys(shift, shift).is_empty());
}
