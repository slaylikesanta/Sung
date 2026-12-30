# rusty-glass

Material surfaces for [Rune](https://github.com/anomalyco/rune): buttons, bars, panels and menus that are
opaque, throw the shadow of their elevation, answer a press with a ripple, and slide out from behind one
another. The crate and its types still have the name of the glass they once were.

## Quick start

A play button. While music plays, a second button comes out from behind it.

```rust,no_run
use rune::{App, AppSpec, Color, Cx, El, TextStyle, row, text};
use rusty_glass::{Env, Glass, GlassCompositor, Stage};

#[derive(Default)]
struct Player {
    glass: Stage,
    playing: bool,
}

fn view(player: &Player, cx: &mut Cx<Player>) -> El {
    player.glass.set_env(Env::of(cx, Color::BLACK));
    let quiet = Glass::icon(Color::WHITE, Color::BLACK);
    let loud = Glass::icon(Color::BLACK, Color::WHITE);
    let sign = |name: &str| text(name).font(TextStyle::new(24.0, 700.0));

    let mut group = player.glass.group("transport");
    let play = group
        .piece("play", if player.playing { loud } else { quiet })
        .size(128.0, 96.0)
        .radius(28.0)
        .label(if player.playing { "Pause" } else { "Play" })
        .on_press(|player: &mut Player| player.playing = !player.playing)
        .inked(sign(if player.playing { "II" } else { "▶" }))
        .el();
    let next = group
        .piece("next", quiet)
        .size(64.0, 96.0)
        .pill()
        .behind("play")
        .shown(player.playing)
        .label("Next")
        .on_press(|_: &mut Player| {})
        .inked(sign("»"))
        .el();
    rune::el()
        .w_full()
        .h_full()
        .child(rune::el().absolute(0.0, 0.0).size(200.0, 320.0).fill(Color::srgb(0x00ef_476f)))
        .child(row().absolute(80.0, 80.0).child(group.el(row().gap(8.0).child(play).child(next))))
}

fn main() {
    // The driver starts to work before the window asks for it.
    let _warming = rusty_glass::warm();
    App::new(AppSpec::<Player> {
        ..AppSpec::new("player", (480.0, 320.0), Player::default, view)
    })
    .compositor(GlassCompositor::new(|player: &Player| &player.glass))
    .run();
}
```

`cargo run -p rusty-glass --example gallery` shows everything the crate does in one window.
`examples/gallery/menu.rs` is a menu whose items unroll out of its button, on the public API alone.

## Which surface

| | carries | contrast | shadow |
|---|---|---|---|
| `Glass::regular` | text of any size | 4.5 to 1 | yes |
| `Glass::icon` | a symbol | 3 to 1 | no |

An ink that does not reach its contrast on the tone is made stronger until it does. `Env::ink_at` gives a
quieter ink for secondary text that keeps the same promise, `Env::fill` the shade of a hovered or pressed
part, and `Env::ink_on` a quiet ink that can be read on it and beside it.

## How it moves

The app holds one `bool` per piece and passes it to `Piece::shown`. The `Stage` holds everything that
moves, steps it on springs once per frame without running the view again, and lets go of a piece when
its element has left the view. A motion can be turned round at any moment and goes on with the speed
it has.

`Piece::behind` lets a piece slide out from behind another. With `Piece::opens` the outline of a button
becomes that of a menu, in place, and uncovers rows that stand still. `Piece::quick` is
for titles and messages, which must not be a scene of their own.

A pressed piece grows and its neighbours in the group give way. Buttons take keyboard focus and answer
Enter and Space.

## What it asks of an app

- Pieces that can meet belong to one `Group`, which paints them from the back to the front.
- Keep an element in the view with `shown(false)` to send it away. One that is left out is gone at
  once.
- A group shows at most `MAX_PIECES` pieces with their shadows. More are painted plain.

## Known limits

- A surface and what stands on it are drawn one frame after the input that moves them, together. That
  is the price of stepping both from the same frame.
- With reduced motion pieces fade where they stand.

The module `material` explains the colours and `shape` the outline.
