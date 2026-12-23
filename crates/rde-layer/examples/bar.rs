//! Manual check of the platform: a bar, a wallpaper and the window list.
use rde_layer::*;
use slint::ComponentHandle;

slint::slint! {
    #[edition = "1.19"]
    export component Bar inherits Window {
        in property <string> info;
        background: #223;
        HorizontalLayout {
            padding: 4px; spacing: 8px;
            Rectangle { width: 80px; border-radius: 4px; background: t.pressed ? #f80 : #48c;
                Text { text: "Menu"; color: white; } t := TouchArea {} }
            Text { text: root.info; color: white; vertical-alignment: center; }
            Text { text: "שלום"; color: white; vertical-alignment: center; }
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    init()?;
    let full = Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT;
    let _wallpaper = solid(
        LayerOptions {
            layer: Layer::Background,
            anchor: full,
            exclusive_zone: -1,
            ..Default::default()
        },
        [0x2b, 0x5b, 0x84, 255],
        |_| {},
    );
    let options = LayerOptions {
        anchor: Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
        size: (0, 32),
        exclusive_zone: 32,
        ..Default::default()
    };
    let bar = create(options, Bar::new)?;
    let weak = bar.as_weak();
    on_toplevels(move |list| {
        let names: Vec<_> = list.iter().map(|t| format!("{} [{}]", t.title, t.app_id)).collect();
        weak.unwrap().set_info(names.join(" | ").into());
    });
    bar.show()?;
    slint::run_event_loop_until_quit()?;
    Ok(())
}
