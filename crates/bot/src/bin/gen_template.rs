//! Regenerate the module tables section of template.yaml from every installed module's
//! `tables()`. Run after adding a module or changing its tables:
//!
//!     cargo run --bin gen-template

fn main() -> Result<(), ferris_core::Error> {
    let template = std::fs::read_to_string(ferris_bot::TEMPLATE_PATH)?;
    let rendered = ferris_bot::render_template(&template)?;
    if rendered == template {
        println!("template.yaml is up to date");
    } else {
        std::fs::write(ferris_bot::TEMPLATE_PATH, rendered)?;
        println!("Updated the module tables in template.yaml; review the diff before deploying");
    }
    Ok(())
}
