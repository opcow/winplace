//! winplace: launch a program and put its main window at a fixed position and size.
//! See launch.rs.

#![windows_subsystem = "windows"]

mod launch;
mod win;

fn main() {
    launch::main()
}
