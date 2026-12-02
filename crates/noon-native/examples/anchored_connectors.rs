//! Render the same two-card connector scene as the Python example.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    noon_native::run_live_program(noon::example_scenes::anchored_connectors::program()?)?;
    Ok(())
}
