// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let mut args = std::env::args_os().skip(1);
    if args.next().is_some_and(|a| a == "mcp") {
        // The MCP server is this executable with `mcp <config-dir> <connection-id>`.
        let result = match (args.next(), args.next()) {
            (Some(dir), Some(id)) => dbique_lib::mcp::serve(dir.into(), &id.to_string_lossy()),
            _ => Err(dbique_lib::error::AppError::Invalid(
                "usage: dbique mcp <config-dir> <connection-id>".into(),
            )),
        };
        if let Err(e) = result {
            eprintln!("dbique mcp: {e}");
            std::process::exit(1);
        }
        return;
    }
    dbique_lib::run()
}
