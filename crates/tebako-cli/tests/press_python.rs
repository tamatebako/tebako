//! The python press end to end, opt-in: stage → vendor → flatten → image
//! → stitch → RUN, then the committed-recipe parity leg: the recipe the
//! press emits is committed beside a fresh project copy and re-pressed —
//! the same recipe produces a byte-identical package (arc 02's
//! acceptance). The fixture needs an installed python pair and network
//! (pip's build isolation fetches the project's build backend — the
//! wheel-only closure contract is about the DEPENDENCIES, and this
//! fixture declares none).
//!
//!   TEBAKO_PYTHON_PAIR=<store>/runtimes/python-<lv>-<ver>-<triplet>/<exe> \
//!   TEBAKO_PYTHON_IMAGE=<…>/<…>.tfs \
//!   cargo test -p tebako-cli --test press_python -- --ignored
//!
//! The store is synthesized from the pair's own directory, so the press
//! resolves from cache (no registry) exactly as a real user's store would
//! after `tebako run python` has run once.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn tebako_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_tebako"))
}

fn pair() -> Option<(PathBuf, PathBuf)> {
    let exe = std::env::var_os("TEBAKO_PYTHON_PAIR")?;
    let image = std::env::var_os("TEBAKO_PYTHON_IMAGE")?;
    Some((PathBuf::from(exe), PathBuf::from(image)))
}

/// A scratch store carrying the pair under its canonical entry name.
fn seeded_store(pair_exe: &Path, pair_image: &Path) -> PathBuf {
    let store =
        std::env::temp_dir().join(format!("tebako-press-python-store-{}", std::process::id()));
    let _ = fs::remove_dir_all(&store);
    let entry = pair_exe
        .parent()
        .expect("the pair exe lives in its entry directory");
    let name = entry
        .file_name()
        .expect("the entry directory has a name")
        .to_owned();
    let dst = store.join("runtimes").join(&name);
    fs::create_dir_all(&dst).unwrap();
    for item in fs::read_dir(entry).unwrap() {
        let item = item.unwrap();
        let target = dst.join(item.file_name());
        if item.path().is_dir() {
            continue;
        }
        fs::copy(item.path(), target).unwrap();
    }
    let image_name = pair_image
        .file_name()
        .expect("the image has a name")
        .to_owned();
    if !dst.join(&image_name).is_file() {
        fs::copy(pair_image, dst.join(&image_name)).unwrap();
    }
    fs::write(store.join("config.yaml"), "registries: []\n").unwrap();
    store
}

#[test]
#[ignore = "needs TEBAKO_PYTHON_PAIR and TEBAKO_PYTHON_IMAGE (a real installed python pair)"]
fn a_python_project_presses_into_a_runnable_package() {
    let Some((exe, image)) = pair() else {
        panic!("set TEBAKO_PYTHON_PAIR and TEBAKO_PYTHON_IMAGE to a real installed python pair");
    };
    let store = seeded_store(&exe, &image);

    let project =
        std::env::temp_dir().join(format!("tebako-press-python-proj-{}", std::process::id()));
    let _ = fs::remove_dir_all(&project);
    fs::create_dir_all(project.join("src").join("hello_py")).unwrap();
    fs::write(
        project.join("pyproject.toml"),
        "[build-system]\nrequires = [\"setuptools>=61\"]\nbuild-backend = \"setuptools.build_meta\"\n\n[project]\nname = \"hello-py-press\"\nversion = \"0.1.0\"\nrequires-python = \">=3.11\"\n\n[project.scripts]\nhello-py-press = \"hello_py.cli:main\"\n",
    )
    .unwrap();
    // The lockfile-true gate: the file must exist; an empty closure is a
    // comment away.
    fs::write(project.join("requirements.txt"), "# empty closure\n").unwrap();
    fs::write(project.join("src").join("hello_py").join("__init__.py"), "").unwrap();
    fs::write(
        project.join("src").join("hello_py").join("cli.py"),
        "def main():\n    print('python press ok')\n",
    )
    .unwrap();

    let press = Command::new(tebako_bin())
        .args(["press", "--emit-recipe"])
        .current_dir(&project)
        .env("TEBAKO_HOME", &store)
        .env("TEBAKO_NO_PROGRESS", "1")
        .env("SOURCE_DATE_EPOCH", "1700000000")
        .output()
        .expect("the CLI must run");
    let stdout = String::from_utf8_lossy(&press.stdout);
    let stderr = String::from_utf8_lossy(&press.stderr);
    assert!(press.status.success(), "press failed: {stdout}{stderr}");
    // The package lands where the press said it landed.
    let created = stdout
        .lines()
        .find_map(|l| {
            l.strip_prefix("Created tebako package at \"")
                .and_then(|rest| rest.strip_suffix('"'))
        })
        .unwrap_or_else(|| panic!("the press names its package: {stdout}{stderr}"));
    let package = PathBuf::from(created);
    assert!(package.is_file(), "the package must exist: {created}");
    let recipe = project.join("Tebakofile");
    assert!(recipe.is_file(), "the press emitted its recipe");
    let first_package = fs::read(&package).unwrap();

    let run = Command::new(&package)
        .env("TEBAKO_HOME", &store)
        .env("TEBAKO_NO_PROGRESS", "1")
        .output()
        .expect("the package must run");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(run.status.success(), "package failed: {stdout}{stderr}");
    assert!(
        stdout.contains("python press ok"),
        "the payload's console script must run: {stdout}{stderr}"
    );

    // tebako#1162's re-press: the default output IS the entry's path on
    // this arm (a console script carries no extension to strip), so the
    // second press finds its own previous package there — its own output,
    // not the native-entry mistake, and not payload material for the
    // staging copy. The press must succeed and the package must still run.
    let repress = Command::new(tebako_bin())
        .arg("press")
        .current_dir(&project)
        .env("TEBAKO_HOME", &store)
        .env("TEBAKO_NO_PROGRESS", "1")
        .env("SOURCE_DATE_EPOCH", "1700000000")
        .output()
        .expect("the CLI must run");
    let stdout = String::from_utf8_lossy(&repress.stdout);
    let stderr = String::from_utf8_lossy(&repress.stderr);
    assert!(
        repress.status.success(),
        "the re-press over its own output must succeed: {stdout}{stderr}"
    );
    let rerun = Command::new(&package)
        .env("TEBAKO_HOME", &store)
        .env("TEBAKO_NO_PROGRESS", "1")
        .output()
        .expect("the package must run");
    let stdout = String::from_utf8_lossy(&rerun.stdout);
    let stderr = String::from_utf8_lossy(&rerun.stderr);
    assert!(
        rerun.status.success(),
        "re-pressed package failed: {stdout}{stderr}"
    );
    assert!(
        stdout.contains("python press ok"),
        "the re-pressed payload's console script must run: {stdout}{stderr}"
    );

    assert_eq!(
        fs::read(&package).unwrap(),
        first_package,
        "an unchanged re-press at a pinned epoch is byte-identical"
    );

    // arc 02's acceptance: the same recipe pressed through a committed
    // feedstock entry (the emitted Tebakofile beside a fresh project copy)
    // and the zero-ceremony project-dir press produce byte-comparable
    // packages.
    let committed = project.with_file_name(format!(
        "tebako-press-python-recipe-proj-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&committed);
    fs::create_dir_all(committed.join("src").join("hello_py")).unwrap();
    for name in ["pyproject.toml", "requirements.txt", "Tebakofile"] {
        fs::copy(project.join(name), committed.join(name)).unwrap();
    }
    for name in ["__init__.py", "cli.py"] {
        fs::copy(
            project.join("src").join("hello_py").join(name),
            committed.join("src").join("hello_py").join(name),
        )
        .unwrap();
    }
    let recipe_press = Command::new(tebako_bin())
        .args(["press", "--recipe", "Tebakofile"])
        .current_dir(&committed)
        .env("TEBAKO_HOME", &store)
        .env("TEBAKO_NO_PROGRESS", "1")
        .env("SOURCE_DATE_EPOCH", "1700000000")
        .output()
        .expect("the CLI must run");
    let stdout = String::from_utf8_lossy(&recipe_press.stdout);
    let stderr = String::from_utf8_lossy(&recipe_press.stderr);
    assert!(
        recipe_press.status.success(),
        "the recipe press failed: {stdout}{stderr}"
    );
    let recipe_package = committed.join("hello-py-press");
    assert!(
        recipe_package.is_file(),
        "the recipe press lands the package beside the project: {stdout}{stderr}"
    );
    assert_eq!(
        fs::read(&recipe_package).unwrap(),
        first_package,
        "the committed recipe press and the zero-ceremony press must produce byte-comparable packages"
    );
    let recipe_run = Command::new(&recipe_package)
        .env("TEBAKO_HOME", &store)
        .env("TEBAKO_NO_PROGRESS", "1")
        .output()
        .expect("the recipe-pressed package must run");
    let stdout = String::from_utf8_lossy(&recipe_run.stdout);
    let stderr = String::from_utf8_lossy(&recipe_run.stderr);
    assert!(
        recipe_run.status.success(),
        "package failed: {stdout}{stderr}"
    );
    assert!(
        stdout.contains("python press ok"),
        "the recipe-pressed payload's console script must run: {stdout}{stderr}"
    );

    let _ = fs::remove_dir_all(&committed);
    let _ = fs::remove_dir_all(&project);
    let _ = fs::remove_dir_all(&store);
}
