//! Recompila quando uma migração muda (o `sqlx::migrate!()` embute os arquivos no binário).

fn main() {
    println!("cargo:rerun-if-changed=migrations");
}
