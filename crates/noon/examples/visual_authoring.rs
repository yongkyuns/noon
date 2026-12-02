//! Reopen the engine-owned diagram and print its ordinary Python equivalent.
//! Run with `cargo run -p noon --features authoring-files --example visual_authoring`.

use noon::{example_scenes::visual_authoring, Scene};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut preview = visual_authoring::preview()?;
    preview.seek_authoring_preview(1.5)?;
    let authored = preview.scene().encode_authoring_file()?;
    let reopened = Scene::decode_authoring_file(&authored)?;
    print!("{}", reopened.scene().to_authoring_python()?);
    Ok(())
}
