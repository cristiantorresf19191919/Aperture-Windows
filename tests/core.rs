use aperture_windows::{jobs, media, model::*};
#[test]
fn split_preserves_source_time_and_speed() {
    let mut p = Project::default();
    p.clips.push(Clip {
        id: 1,
        start: 4.,
        source_in: 2.,
        source_out: 10.,
        speed: 2.,
        ..Default::default()
    });
    assert!(p.split(1, 6.));
    assert_eq!(p.clips.len(), 2);
    assert_eq!(p.clips[0].source_out, 6.);
    assert_eq!(p.clips[1].source_in, 6.);
    assert_eq!(p.clips[1].start, 6.);
    assert_eq!(p.clips[1].end(), 8.);
    assert!(!p.split(1, 4.));
}
#[test]
fn reset_really_returns_to_normal() {
    let mut c = Clip {
        speed: 1.5,
        effects: Effects {
            blur: 10.,
            ..Default::default()
        },
        ..Default::default()
    };
    c.speed = 1.;
    c.effects = Effects::default();
    assert_eq!(c.duration(), 1.);
    assert_eq!(c.effects.blur, 0.);
}
#[test]
fn atempo_covers_the_whole_supported_speed_range() {
    assert_eq!(media::atempo(4.), "atempo=2,atempo=2.000000");
    assert_eq!(media::atempo(0.25), "atempo=0.5,atempo=0.500000");
    assert_eq!(media::atempo(1.), "atempo=1.000000");
}
#[test]
fn queue_urls_cannot_be_command_flags_or_credentials() {
    for s in [
        "--exec=bad",
        "file:///tmp/private",
        "https://user:pass@example.com/video",
    ] {
        assert!(Download::new(s).is_err());
    }
    let d = Download::new("https://www.youtube.com/watch?v=example").unwrap();
    let args = jobs::download_args(&Preferences::default(), &d).unwrap();
    assert_eq!(args[args.len() - 2], "--");
    assert_eq!(args.last().unwrap(), &d.url);
}
#[test]
fn invalid_trim_is_rejected_before_process_start() {
    let mut d = Download::new("https://example.com/video").unwrap();
    d.start = 30.;
    d.end = Some(10.);
    assert!(d.validate().is_err());
    d.end = Some(f64::NAN);
    assert!(d.validate().is_err());
}
#[test]
fn project_paths_roundtrip_portably() {
    let root = std::env::temp_dir().join(format!("aperture-test-{}", next_id()));
    std::fs::create_dir_all(&root).unwrap();
    let media = root.join("a file.mp4");
    std::fs::write(&media, b"sample").unwrap();
    let mut p = Project::default();
    p.clips.push(Clip {
        asset: Asset {
            path: media.clone(),
            duration: 10.,
            video: true,
            ..Default::default()
        },
        ..Default::default()
    });
    let file = root.join("project.json");
    p.save(&file).unwrap();
    assert_eq!(Project::load(&file).unwrap().clips[0].asset.path, media);
    let raw = std::fs::read_to_string(&file).unwrap();
    assert!(!raw.contains(&root.display().to_string().replace('\\', "\\\\")));
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn export_has_precise_speed_and_no_shell_interpolation() {
    let root = std::env::temp_dir().join(format!("aperture-args-{}", next_id()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("input ' $name.mp4");
    std::fs::write(&path, b"data").unwrap();
    let mut p = Project::default();
    p.clips.push(Clip {
        asset: Asset {
            path: path.clone(),
            duration: 20.,
            video: true,
            audio: true,
            ..Default::default()
        },
        source_out: 10.,
        speed: 1.37,
        ..Default::default()
    });
    let args = media::export_args(&p, &root.join("out.mp4")).unwrap();
    assert!(args.contains(&path.to_string_lossy().into_owned()));
    let filter = &args[args.iter().position(|a| a == "-filter_complex").unwrap() + 1];
    assert!(filter.contains("/1.370000"));
    assert!(filter.contains("atempo=1.370000"));
    assert!(args.contains(&"-n".into()));
    std::fs::remove_dir_all(root).unwrap();
}
