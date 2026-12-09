//! Compile l'amalgame SQLite (`vendor/sqlite3.c`, voie C de D1) avec le compilateur C du système.
//! Aucune crate : `cc` n'est pas au Cargo.lock de ce dépôt, et l'appel direct tient en vingt lignes.
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=vendor/sqlite3.c");
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR est posé par cargo"));
    let cc = std::env::var("CC").unwrap_or_else(|_| "cc".into());
    let objet = out.join("sqlite3.o");
    let st = Command::new(&cc)
        .args(["-c", "-O2", "-fPIC", "-DSQLITE_THREADSAFE=1", "-DSQLITE_OMIT_LOAD_EXTENSION", "-DSQLITE_DEFAULT_MEMSTATUS=0"])
        .arg("vendor/sqlite3.c")
        .arg("-o")
        .arg(&objet)
        .status()
        .unwrap_or_else(|e| panic!("compilateur C {cc} introuvable : {e}"));
    assert!(st.success(), "compilation de sqlite3.c en échec");
    let lib = out.join("libsqlite3.a");
    let st = Command::new("ar").arg("rcs").arg(&lib).arg(&objet).status().expect("ar introuvable");
    assert!(st.success(), "ar en échec");
    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=sqlite3");
}
