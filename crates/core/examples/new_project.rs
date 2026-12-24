//! Creates a project from the command line:
//! `cargo run -p solder-core --example new_project -- <folder> <name> <template> <board>`

use solder_core::{board, project};

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [folder, name, template, board_id] = &args[..] else {
        anyhow::bail!("usage: new_project <folder> <name> <template> <board>");
    };
    let template = project::Template::ALL.into_iter().find(|t| t.slug() == template);
    let (Some(template), Some(board)) = (template, board::by_id(board_id)) else {
        anyhow::bail!("unknown template or board");
    };
    println!("{}", project::create(folder.as_ref(), name, template, board)?.root.display());
    Ok(())
}
