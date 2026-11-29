//! The modules installed in the deployed bot.
//!
//! To install a module, add its crate to this crate's Cargo.toml and add it to `modules()`.

use ferris_core::{Module, Registry, Result};

pub fn modules() -> Vec<Box<dyn Module>> {
    vec![
        Box::new(ferris_ping::Ping),
        Box::new(ferris_checkin::Checkin),
        Box::new(ferris_birthdays::Birthdays),
    ]
}

pub fn registry() -> Result<Registry> {
    Registry::new(modules())
}

pub const TEMPLATE_PATH: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../template.yaml");
const BEGIN: &str = "  # BEGIN MODULE TABLES";
const END: &str = "  # END MODULE TABLES";

/// `template` with its module tables section regenerated from the modules' `tables()`
pub fn render_template(template: &str) -> Result<String> {
    let start = template.find(BEGIN).ok_or("template.yaml has no BEGIN MODULE TABLES marker")?;
    let end = template.find(END).ok_or("template.yaml has no END MODULE TABLES marker")?;
    let after_begin = start + template[start..].find('\n').ok_or("malformed marker")? + 1;
    Ok(format!(
        "{}{}{}",
        &template[..after_begin],
        registry()?.cloudformation()?,
        &template[end..],
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn installed_modules_dont_collide() {
        // Fails CI if two modules share a name or a command name
        let registry = super::registry().unwrap();
        assert!(!registry.commands().is_empty());
    }

    #[test]
    fn template_matches_module_tables() {
        let template = std::fs::read_to_string(super::TEMPLATE_PATH).unwrap();
        assert!(
            super::render_template(&template).unwrap() == template,
            "template.yaml is out of date with the modules' tables(); run `cargo run --bin gen-template`"
        );
    }
}
