//! Run the seekable parametric surface Create demo with the native Rust viewer.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    noon_native::run_live_program(noon::example_scenes::surface_create::program()?)?;
    Ok(())
}
