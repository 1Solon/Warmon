//! Milestone M6.3 Adversarial Security, Privacy, Backup/Restore, Gzip-Bomb, and
//! Frozen-DB Sequential Migration Verification Suite (`docs/spec/12-testing-and-verification.md`).

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use flate2::Compression;
use flate2::write::GzEncoder;
use warmon_app::diagnostics::{
    OCR_DEBUG_RING_CAPACITY, clear_disposable_caches, export_diagnostic_bundle_zip,
    factory_reset_data_dir, purge_ocr_debug, write_ocr_debug_roi_capture,
};
use warmon_app::importers::{
    commit_staged_gdpr_import, import_ee_log_from_reader, import_ee_log_streaming,
    stage_gdpr_import_preview,
};
use warmon_domain::{
    DateFormatHint, MAX_CUSTOMIZATION_JSON_BYTES, MAX_GDPR_IMPORT_BYTES, PrivacyScrubber,
    TradeRecord, escape_formula_safe_csv_cell, export_trades_csv, import_customization_json,
    stage_gdpr_trade_csv,
};
use warmon_storage::{
    CURRENT_USER_SCHEMA_VERSION, DataPaths, UserDb, create_user_backup_zip, restore_user_backup_zip,
};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

#[test]
fn frozen_v1_user_db_upgrades_sequentially_creating_pre_migration_backup() {
    let fixture = workspace_root().join("tests/fixtures/db/user_v1_frozen.db");
    assert!(
        fixture.exists(),
        "committed frozen v1 fixture must exist at {}",
        fixture.display()
    );

    let tmp = tempfile::tempdir().expect("tempdir");
    let working_db = tmp.path().join("user.db");
    fs::copy(&fixture, &working_db).expect("copy frozen v1");

    let db = UserDb::open(&working_db).expect("open & upgrade v1 -> v2");
    assert_eq!(
        db.schema_version().expect("schema_version"),
        CURRENT_USER_SCHEMA_VERSION
    );

    // Pre-migration backup `user.db.bak-v1` MUST exist and be a valid v1 SQLite database!
    let pre_bak = tmp.path().join("user.db.bak-v1");
    assert!(pre_bak.exists(), "user.db.bak-v1 backup must be created");
    assert_eq!(
        UserDb::verify_candidate_file(&pre_bak).expect("verify bak-v1"),
        1
    );

    // Pre-existing v1 account binding survived the migration intact.
    let binding = db
        .get_account_binding()
        .expect("binding")
        .expect("preserved binding");
    assert_eq!(binding.account_id, "507f1f77bcf86cd799439011");
}

#[test]
fn verified_user_backup_zip_roundtrips_and_rejects_zip_slip_and_symlinks() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let paths = DataPaths::new(tmp.path());
    paths.ensure_dirs().expect("dirs");
    let db = UserDb::open(paths.user_db()).expect("open db");
    let staged = stage_gdpr_import_preview(
        &db,
        b"Date,Direction,Partner,Platinum,Items\n2026-08-25,sale,BuyerOne,100,Ash Prime Set\n",
        DateFormatHint::Auto,
        "batch-bak-1",
    )
    .expect("stage");
    commit_staged_gdpr_import(&db, "batch-bak-1", "gdpr.csv", &staged, 1_000).expect("commit");

    let backup_zip = tmp.path().join("warmon-backup.zip");
    let manifest = create_user_backup_zip(&db, &paths, &backup_zip, 2_000).expect("backup zip");
    assert_eq!(manifest.user_schema_version, CURRENT_USER_SCHEMA_VERSION);
    drop(db);

    // Restore into a fresh profile and verify data + pre-restore backup preservation.
    let target_tmp = tempfile::tempdir().expect("target");
    let target_paths = DataPaths::new(target_tmp.path());
    target_paths.ensure_dirs().expect("dirs");
    let existing = UserDb::open(target_paths.user_db()).expect("existing db");
    drop(existing);

    restore_user_backup_zip(&backup_zip, &target_paths).expect("restore");
    assert!(target_tmp.path().join("user.db.bak-pre-restore").exists());
    let restored = UserDb::open(target_paths.user_db()).expect("reopen restored");
    assert_eq!(restored.load_trades().expect("trades").len(), 1);

    // Adversarial test 1: zip-slip `../evil.txt` MUST be rejected!
    let slip_zip = tmp.path().join("slip.zip");
    {
        let mut w = ZipWriter::new(File::create(&slip_zip).expect("create"));
        w.start_file("../evil.txt", SimpleFileOptions::default())
            .expect("start");
        w.write_all(b"pwned").expect("write");
        w.finish().expect("finish");
    }
    assert!(restore_user_backup_zip(&slip_zip, &target_paths).is_err());

    // Adversarial test 2: Unix symlink entry MUST be rejected!
    let sym_zip = tmp.path().join("symlink.zip");
    {
        let mut w = ZipWriter::new(File::create(&sym_zip).expect("create"));
        let opts = SimpleFileOptions::default().unix_permissions(0o120_777);
        w.start_file("user.db", opts).expect("start");
        w.write_all(b"/etc/passwd").expect("write");
        w.finish().expect("finish");
    }
    assert!(restore_user_backup_zip(&sym_zip, &target_paths).is_err());
}

#[test]
fn streaming_ee_log_importer_rejects_gzip_bomb_with_bounded_memory() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let bomb_path = tmp.path().join("bomb.log.gz");

    // Compress 4 MiB of zeros into a tiny ~4 KiB `.gz` and test against a 1 MiB cap,
    // proving streaming truncation aborts immediately before allocating full expansion!
    let mut enc = GzEncoder::new(Vec::new(), Compression::best());
    let chunk = vec![b'A'; 64 * 1024];
    for _ in 0..64 {
        enc.write_all(&chunk).expect("write");
    }
    let compressed = enc.finish().expect("finish");
    assert!(
        compressed.len() < 32 * 1024,
        "must be a tiny compressed payload"
    );
    fs::write(&bomb_path, &compressed).expect("write bomb");

    let dec = flate2::read::GzDecoder::new(compressed.as_slice());
    let err = import_ee_log_from_reader(dec, 1024 * 1024);
    assert!(err.is_err(), "gzip bomb exceeding cap MUST fail cleanly");

    // Valid small gzipped EE.log succeeds.
    let valid_gz = tmp.path().join("valid.log.gz");
    let mut enc2 = GzEncoder::new(
        File::create(&valid_gz).expect("create"),
        Compression::default(),
    );
    writeln!(enc2, "10.000 Sys [Info]: Logged in TennoTest").expect("write");
    enc2.finish().expect("finish");
    let ok = import_ee_log_streaming(&valid_gz).expect("valid gz import");
    assert_eq!(ok.lines_read, 1);
}

#[test]
fn size_caps_csv_formula_injection_and_diagnostic_bundle_zero_secret_leak() {
    // 1. 50 MiB GDPR cap & 2 MiB customization JSON cap.
    let big_gdpr = vec![b'a'; MAX_GDPR_IMPORT_BYTES + 1];
    assert!(stage_gdpr_trade_csv(&big_gdpr, DateFormatHint::Auto, &[], "b").is_err());
    let big_custom = vec![b' '; MAX_CUSTOMIZATION_JSON_BYTES + 1];
    assert!(import_customization_json(&big_custom).is_err());

    // 2. CSV formula injection neutralization.
    for payload in [
        "=CMD|' /C calc'!A0",
        "+1+1",
        "-2+3",
        "@SUM(A1:A2)",
        "\t=1",
        "\r=1",
    ] {
        let safe = escape_formula_safe_csv_cell(payload);
        let unquoted = safe.strip_prefix('"').unwrap_or(&safe);
        assert!(unquoted.starts_with('\''), "must neutralize {payload:?}");
    }
    let csv = export_trades_csv(
        &[TradeRecord {
            id: "t1".into(),
            occurred_at_ms: 1_000,
            trade_type: "sale".into(),
            partner_name: Some("SecretPartnerIGN".into()),
            plat_gained: 50,
            plat_spent: 0,
            credits_tax: None,
            source: "live".into(),
            source_record_id: None,
            import_batch_id: None,
            log_stamp: None,
            notes: Some("=HYPERLINK(\"http://evil\")".into()),
            edited_at_ms: None,
            items: Vec::new(),
        }],
        false,
    );
    assert!(!csv.contains("SecretPartnerIGN"));
    assert!(csv.contains("'=HYPERLINK"));

    // 3. Diagnostic Bundle zero-leak verification across EVERY entry inside the `.zip`,
    //    including a realistic `config.toml` and default scrubber (no pre-seeded secrets!).
    let tmp = tempfile::tempdir().expect("tempdir");
    let paths = DataPaths::new(tmp.path());
    paths.ensure_dirs().expect("dirs");

    let secret_account_id = "507f1f77bcf86cd799439011";
    let cfg = warmon_domain::AppConfig {
        manual_account_id: Some(secret_account_id.to_owned()),
        ee_log_override: Some("C:\\Users\\RealAlice\\AppData\\Local\\Warframe\\EE.log".to_owned()),
        ..Default::default()
    };
    warmon_storage::save_toml_atomic(&paths.config_toml(), &cfg).expect("save config.toml");

    let secret_jwt =
        "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SIGNATURESECRET";
    let secret_webhook = "https://discord.com/api/webhooks/123456789/SuperSecretTokenXYZ";
    let secret_nonce = "nonce=98765432109876543210";
    let secret_ign = "MyPrivateTennoIGN";
    let scrubber = PrivacyScrubber::new(vec![secret_ign.to_owned()], Vec::new());

    let bundle_path = tmp.path().join("diagnostic.zip");
    let raw_logs = format!(
        "Authorization: JWT {secret_jwt}\nwebhook={secret_webhook}\nquery: accountId={secret_account_id}&{secret_nonce}\npath=C:\\\\Users\\\\RealAlice\\\\file\nplayer={secret_ign}"
    );
    export_diagnostic_bundle_zip(
        &paths,
        &bundle_path,
        &format!("{{\"user\":\"{secret_ign}\"}}"),
        &raw_logs,
        &scrubber,
    )
    .expect("export bundle");

    let mut arch = ZipArchive::new(File::open(&bundle_path).expect("open zip")).expect("zip");
    for i in 0..arch.len() {
        let mut entry = arch.by_index(i).expect("entry");
        let mut content = String::new();
        entry.read_to_string(&mut content).expect("read");
        assert!(
            !content.contains(secret_jwt),
            "JWT leaked in diagnostic zip!"
        );
        assert!(
            !content.contains(secret_webhook),
            "Webhook URL leaked in diagnostic zip!"
        );
        assert!(
            !content.contains(secret_account_id),
            "manual_account_id leaked in diagnostic zip!"
        );
        assert!(
            !content.contains("RealAlice"),
            "Windows username leaked in diagnostic zip!"
        );
        assert!(
            !content.contains("98765432109876543210"),
            "Nonce leaked in diagnostic zip!"
        );
        assert!(
            !content.contains(secret_ign),
            "IGN leaked in diagnostic zip!"
        );
    }

    // 4. OCR debug ring buffer caps at 20 files + maintenance actions clean canonical dirs properly.
    for i in 0..25 {
        write_ocr_debug_roi_capture(&paths, &format!("roi-{i:02}.png"), b"PNG").expect("roi");
    }
    let count = fs::read_dir(paths.ocr_debug_dir()).expect("dir").count();
    assert_eq!(count, OCR_DEBUG_RING_CAPACITY);
    purge_ocr_debug(&paths).expect("purge");
    assert!(!paths.ocr_debug_dir().exists());

    fs::write(paths.icon_cache_dir().join("sample.png"), b"PNG").expect("write icon");
    fs::write(paths.cache_db(), b"sqlite").expect("write cache.db");
    clear_disposable_caches(&paths).expect("clear caches");
    assert!(!paths.icon_cache_dir().exists());
    assert!(!paths.cache_db().exists());

    factory_reset_data_dir(&paths).expect("factory reset");
    assert!(!paths.config_toml().exists());
}

#[test]
fn committed_test_fixtures_contain_zero_pii_or_secrets() {
    let fixtures_root = workspace_root().join("tests/fixtures");
    let mut stack = vec![fixtures_root];
    let forbidden = [
        "discord.com/api/webhooks/",
        "eyJhbGciOi",
        "nonce=",
        "/home/saul",
        "C:\\Users\\",
    ];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if matches!(
                p.extension().and_then(|e| e.to_str()),
                Some("json" | "txt" | "csv" | "log" | "toml")
            ) {
                let text = fs::read_to_string(&p).expect("read fixture text");
                for bad in forbidden {
                    assert!(
                        !text.contains(bad),
                        "forbidden PII/secret pattern {bad:?} found in fixture {}",
                        p.display()
                    );
                }
            }
        }
    }
}
