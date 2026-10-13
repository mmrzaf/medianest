#![allow(clippy::expect_used, clippy::unwrap_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

struct Cli {
    home: tempfile::TempDir,
    library: PathBuf,
}

impl Cli {
    fn new() -> Self {
        let home = tempfile::tempdir().expect("home");
        let library = home.path().join("Library");
        Self { home, library }
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_medianest-cli"))
            .arg("--library")
            .arg(&self.library)
            .args(args)
            .env("HOME", self.home.path())
            .env("XDG_CACHE_HOME", self.home.path().join("cache"))
            .env("XDG_DATA_HOME", self.home.path().join("data"))
            .output()
            .expect("run medianest-cli")
    }

    fn ok(&self, args: &[&str]) -> String {
        let output = self.run(args);
        assert!(
            output.status.success(),
            "medianest-cli {args:?} failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn json(&self, args: &[&str]) -> serde_json::Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        serde_json::from_str(&self.ok(&all)).expect("json output")
    }
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../medianest-media/tests/fixtures")
}

#[test]
fn full_workflow_from_the_command_line() {
    let cli = Cli::new();
    let init = Command::new(env!("CARGO_BIN_EXE_medianest-cli"))
        .arg("init")
        .arg(&cli.library)
        .output()
        .expect("init");
    assert!(
        init.status.success(),
        "{}",
        String::from_utf8_lossy(&init.stderr)
    );

    let card = cli.home.path().join("card");
    std::fs::create_dir_all(&card).expect("card");
    for name in ["camera.jpg", "phone.jpg", "rotated.heic"] {
        std::fs::copy(fixtures().join(name), card.join(name)).expect("fixture");
    }
    let dry = cli.ok(&["import", "--dry-run", card.to_str().unwrap()]);
    assert!(dry.contains("3 new items"), "{dry}");
    assert!(dry.contains("Dry run"));
    let imported = cli.ok(&["import", card.to_str().unwrap()]);
    assert!(imported.contains("Imported 3 items"), "{imported}");
    assert!(cli.library.join("Media/2019/08/10/camera.jpg").is_file());

    // Thumbnails for every format, including HEIC through the helper process.
    let thumbs = cli.ok(&["thumbnails"]);
    assert!(thumbs.contains("up to date"), "{thumbs}");
    let health = cli.json(&["health"]);
    assert_eq!(health["stats"]["thumbs_failed"], 0, "{health:#}");
    assert_eq!(health["stats"]["thumbs_pending"], 0);

    let found = cli.json(&["search", "camera:nikon"]);
    let id = found[0]["id"].as_i64().expect("id").to_string();
    cli.ok(&["tag", "add", "Paris trip", &id]);
    cli.ok(&["set", "rating", "5", &id]);
    cli.ok(&["set", "shift", "-1h", &id]);
    let tagged = cli.json(&["search", "tag:\"paris trip\"", "rating:5"]);
    assert_eq!(tagged.as_array().map(Vec::len), Some(1));
    let shown = cli.ok(&["show", &id]);
    assert!(shown.contains("Paris, France"), "{shown}");
    assert!(shown.contains("2019-08-10 13:30"), "{shown}");

    let album = cli.ok(&["album", "create", "Best"]);
    let album_id = album
        .trim()
        .trim_start_matches("Created album #")
        .to_owned();
    cli.ok(&["album", "add", &album_id, &id]);
    assert!(cli.ok(&["album", "list"]).contains("Best"));

    let metadata = cli.home.path().join("meta.json");
    assert!(
        cli.ok(&["export", "metadata", metadata.to_str().unwrap()])
            .contains("1 items")
    );
    assert!(cli.ok(&["backup", "create"]).contains("Backed up"));
    assert!(
        cli.ok(&["review", "list"])
            .contains("Nothing needs your attention")
    );
    assert!(cli.ok(&["info"]).contains("3 photos"));
}

#[test]
fn errors_are_reported_plainly() {
    let cli = Cli::new();
    let output = cli.run(&["info"]);
    assert!(!output.status.success());
    let message = String::from_utf8_lossy(&output.stderr);
    assert!(message.contains("is not a MediaNest library"), "{message}");
}

#[test]
fn moments_trips_and_home_from_the_command_line() {
    let cli = Cli::new();
    cli.ok(&["init", cli.library.to_str().unwrap()]);
    let card = cli.home.path().join("card");
    std::fs::create_dir_all(&card).expect("card");
    for name in ["camera.jpg", "phone.jpg"] {
        std::fs::copy(fixtures().join(name), card.join(name)).expect("fixture");
    }
    cli.ok(&["import", card.to_str().unwrap()]);

    let rebuilt = cli.ok(&["moments", "rebuild"]);
    assert!(rebuilt.contains("moments"), "{rebuilt}");
    let listed = cli.ok(&["moments"]);
    // camera.jpg was taken on Saturday 10 August 2019 at 14:30 in Paris.
    assert!(listed.contains("everyday"), "{listed}");
    assert!(listed.contains("10 Aug 2019 · 1 item"), "{listed}");
    assert!(listed.contains("Saturday afternoon"), "{listed}");
    assert!(listed.contains("Paris"), "{listed}");
    let all = cli.json(&["moments"]);
    assert!(!all.as_array().expect("array").is_empty());
    let in_2019 = cli.json(&["moments", "--year", "2019"]);
    assert_eq!(in_2019.as_array().map(Vec::len), Some(1), "{in_2019:#}");
    assert_eq!(in_2019[0]["kind"], "everyday");
    assert_eq!(in_2019[0]["place"]["city"], "Paris");
    assert!(cli.ok(&["moments", "--trips"]).contains("No trips."));
    assert!(
        cli.json(&["moments", "--trips"])
            .as_array()
            .is_some_and(Vec::is_empty)
    );

    assert!(cli.ok(&["home"]).contains("No home found"));
    assert_eq!(
        cli.json(&["home", "show"])["found"],
        serde_json::Value::Null
    );
    let chosen = cli.ok(&["home", "set", "35.69", "51.39"]);
    assert!(chosen.contains("chosen by you"), "{chosen}");
    assert!(chosen.contains("Tehran"), "{chosen}");
    let far = cli.ok(&["moments", "--year", "2019"]);
    assert!(far.contains("day out"), "{far}");
    assert!(far.contains("Paris · Saturday"), "{far}");
    let day_outs = cli.json(&["search", "is:dayout from:camera"]);
    assert_eq!(day_outs[0]["name"], "camera.jpg", "{day_outs:#}");
    assert!(
        cli.ok(&["search", "is:trip from:camera"])
            .contains("Nothing found.")
    );
    assert!(
        cli.ok(&["search", "--", "-from:camera"])
            .contains("Nothing found.")
    );
    assert!(
        cli.ok(&["search", "is:dayout -from:chats"])
            .contains("camera.jpg")
    );
    let southern = cli.ok(&["home", "set", "-33.87", "151.21"]);
    assert!(southern.contains("Sydney"), "{southern}");
    assert!(!cli.run(&["home", "set", "91", "0"]).status.success());
    assert!(cli.ok(&["home", "auto"]).contains("No home found"));
    assert!(cli.ok(&["moments", "--year", "2019"]).contains("everyday"));
}

#[test]
fn labels_from_the_command_line() {
    let cli = Cli::new();
    cli.ok(&["init", cli.library.to_str().unwrap()]);
    let card = cli.home.path().join("card");
    std::fs::create_dir_all(&card).expect("card");
    std::fs::copy(fixtures().join("camera.jpg"), card.join("camera.jpg")).expect("fixture");
    cli.ok(&["import", card.to_str().unwrap()]);
    let id = cli.json(&["search", "camera"])[0]["id"]
        .as_i64()
        .expect("id")
        .to_string();

    assert!(cli.ok(&["labels"]).contains("No labels."));
    assert!(
        cli.ok(&["labels", "status"])
            .contains("No recognition model")
    );
    assert!(!cli.run(&["labels", "update"]).status.success());
    assert!(!cli.run(&["labels", "model", "nowhere"]).status.success());

    cli.ok(&[
        "labels",
        "add",
        "Paris",
        "a photo of Paris",
        "a photo of the Eiffel tower",
    ]);
    let listed = cli.ok(&["labels", "list"]);
    assert!(
        listed.contains("a photo of Paris; a photo of the Eiffel tower"),
        "{listed}"
    );
    cli.ok(&["labels", "confirm", "street", &id]);
    assert!(cli.ok(&["show", &id]).contains("Labels    street ✓"));
    assert_eq!(
        cli.json(&["search", "label:street"])[0]["name"],
        "camera.jpg"
    );
    cli.ok(&["labels", "reject", "street", &id]);
    assert!(
        cli.ok(&["search", "label:street"])
            .contains("Nothing found.")
    );
    assert!(
        !cli.run(&["labels", "reject", "unknown", &id])
            .status
            .success()
    );

    cli.ok(&["labels", "edit", "Paris", "--name", "France"]);
    let labels = cli.json(&["labels"]);
    let france = labels
        .as_array()
        .and_then(|labels| labels.iter().find(|label| label["name"] == "France"))
        .expect("renamed");
    assert_eq!(
        france["phrases"][1], "a photo of the Eiffel tower",
        "phrases are kept"
    );
    cli.ok(&["labels", "remove", "France"]);
    let suggested = cli.ok(&["labels", "suggested"]);
    assert!(suggested.starts_with("Added "), "{suggested}");
    assert!(cli.ok(&["labels", "suggested"]).contains("Added 0"));
    assert!(cli.ok(&["labels"]).contains("a photo of a dog"));
}
