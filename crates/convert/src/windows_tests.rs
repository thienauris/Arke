// Ported from Atlas File Manager (https://github.com/neondeex/atlas-filemanager),
// crates/atlas-core/src/convert/{tests,video_tests}.rs at af38de5. AGPL-3.0; copyright the Atlas authors.
// Changed for Arke: the Windows audio and video tests; an AVI written by hand.

use super::*;
use std::process::Command as Process;

fn pcm_wave(bits: u16, channels: u16, rate: u32, samples: &[u8]) -> Vec<u8> {
    let mut wave = Vec::new();
    let length = samples.len() as u32;
    wave.extend_from_slice(b"RIFF");
    wave.extend_from_slice(&(36 + length + length % 2).to_le_bytes());
    wave.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0");
    wave.extend_from_slice(&channels.to_le_bytes());
    wave.extend_from_slice(&rate.to_le_bytes());
    wave.extend_from_slice(&(rate * u32::from(channels) * u32::from(bits / 8)).to_le_bytes());
    wave.extend_from_slice(&(channels * (bits / 8)).to_le_bytes());
    wave.extend_from_slice(&bits.to_le_bytes());
    wave.extend_from_slice(b"data");
    wave.extend_from_slice(&length.to_le_bytes());
    wave.extend_from_slice(samples);
    if length % 2 != 0 {
        wave.push(0);
    }
    wave
}

/// An uncompressed AVI (24-bit, bottom-up), so the video encoder is tested without FFmpeg.
fn raw_avi(width: u32, height: u32, rate: u32, frames: u32) -> Vec<u8> {
    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        out
    }
    fn list(id: &[u8; 4], kind: &[u8; 4], parts: &[Vec<u8>]) -> Vec<u8> {
        let mut body = kind.to_vec();
        parts.iter().for_each(|part| body.extend_from_slice(part));
        chunk(id, &body)
    }
    let words = |values: &[u32]| -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let size = width * height * 3;
    let main = words(&[
        1_000_000 / rate, size * rate, 0, 0x10, frames, 0, 1, size, width, height, 0, 0, 0, 0,
    ]);
    let mut stream = b"vidsDIB ".to_vec();
    stream.extend(words(&[0, 0, 0, 1, rate, 0, frames, size, u32::MAX, 0]));
    stream.extend(words(&[0, width | (height << 16)]));
    let mut format = words(&[40, width, height]);
    format.extend_from_slice(&1_u16.to_le_bytes());
    format.extend_from_slice(&24_u16.to_le_bytes());
    format.extend(words(&[0, size, 0, 0, 0, 0]));
    let headers = list(
        b"LIST",
        b"hdrl",
        &[
            chunk(b"avih", &main),
            list(
                b"LIST",
                b"strl",
                &[chunk(b"strh", &stream), chunk(b"strf", &format)],
            ),
        ],
    );
    let picture: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
    let pictures: Vec<_> = (0..frames).map(|_| chunk(b"00db", &picture)).collect();
    let index: Vec<u8> = (0..frames)
        .flat_map(|frame| {
            let mut entry = b"00db".to_vec();
            entry.extend(words(&[0x10, 4 + frame * (size + 8), size]));
            entry
        })
        .collect();
    list(
        b"RIFF",
        b"AVI ",
        &[headers, list(b"LIST", b"movi", &pictures), chunk(b"idx1", &index)],
    )
}

#[test]
fn windows_video_turns_an_avi_into_mp4_with_no_external_engine() {
    let mut tools = Tools::discover();
    tools.0.clear();
    assert!(tools.1.h264, "Validation machine needs the Windows H.264 encoder");
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("clip.avi");
    std::fs::write(&source, raw_avi(160, 96, 12, 12)).unwrap();
    for edge in [None, Some(80)] {
        let settings = Settings {
            max_edge: edge,
            ..Settings::default()
        };
        let plan = Plan::build(&[source.clone()], "mp4", settings, tools.clone()).unwrap();
        assert_eq!(plan.commands[0].backend, Backend::SystemVideo);
        let report = execute(&plan, &Arc::new(AtomicBool::new(false)), |_, _, _| {});
        assert!(report.errors().is_empty(), "{edge:?}: {:?}", report.errors());
        let bytes = std::fs::read(&report.outputs()[0]).unwrap();
        assert_eq!(&bytes[4..8], b"ftyp");
        assert!(bytes.windows(4).any(|w| w == b"avc1"));
    }
}

#[test]
fn discovered_windows_codecs_put_audio_on_the_wheel_without_ffmpeg() {
    let mut tools = Tools::discover();
    tools.0.clear();
    let offered: Vec<_> = targets(&[PathBuf::from("song.wav")], &tools)
        .iter()
        .map(|option| option.target.extension)
        .collect();
    for extension in ["mp3", "m4a", "aac", "flac", "aiff", "au"] {
        assert!(offered.contains(&extension), "{extension}: {offered:?}");
    }
}

#[test]
fn windows_audio_encodes_and_decodes_without_external_tools() {
    let mut tools = Tools::discover();
    let independent_reader = tools.get(Tool::Ffmpeg).map(Path::to_path_buf);
    tools.0.clear();
    assert!(
        tools.1.wave,
        "Media Foundation is required on this validation machine"
    );
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("tone.wav");
    let samples: Vec<_> = (0..22050)
        .flat_map(|i| {
            ((f64::from(i) * 440.0 * std::f64::consts::TAU / 44100.0)
                .sin()
                .mul_add(16000.0, 0.0) as i16)
                .to_le_bytes()
        })
        .collect();
    std::fs::write(&source, pcm_wave(16, 1, 44100, &samples)).unwrap();
    for target in ["mp3", "m4a", "aac"] {
        assert!(
            tools.1.supports("wav", target),
            "Missing system {target} encoder"
        );
        let plan = Plan::build(
            &[source.clone()],
            target,
            Settings::default(),
            tools.clone(),
        )
        .unwrap();
        assert!(matches!(plan.commands[0].backend, Backend::SystemAudio));
        let report = execute(&plan, &Arc::new(AtomicBool::new(false)), |_, _, _| {});
        assert!(
            report.errors().is_empty(),
            "{target}: {:?}",
            report.errors()
        );
        let encoded = report.outputs()[0].clone();
        assert!(std::fs::metadata(&encoded).unwrap().len() > 500);
        if let Some(reader) = &independent_reader {
            let decoded = std::process::Command::new(reader)
                .args(["-v", "error", "-i"])
                .arg(&encoded)
                .args(["-f", "f32le", "-acodec", "pcm_f32le", "pipe:1"])
                .output()
                .unwrap();
            assert!(
                decoded.status.success(),
                "{}",
                String::from_utf8_lossy(&decoded.stderr)
            );
            let values: Vec<_> = decoded
                .stdout
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                .collect();
            assert!(values.len() > 20000 && values.len() < 40000);
            assert!(values.iter().all(|v| v.is_finite()));
            let energy =
                values.iter().map(|v| f64::from(*v).powi(2)).sum::<f64>() / values.len() as f64;
            assert!(
                energy > 0.02 && energy < 0.3,
                "{target}: unexpected decoded signal energy {energy}"
            );
        }
        for target in ["flac", "aiff", "au"] {
            let plan = Plan::build(
                &[encoded.clone()],
                target,
                Settings::default(),
                tools.clone(),
            )
            .unwrap();
            assert_eq!(plan.commands[0].backend, Backend::SystemAudio);
            let report = execute(&plan, &Arc::new(AtomicBool::new(false)), |_, _, _| {});
            assert!(
                report.errors().is_empty(),
                "{target}: {:?}",
                report.errors()
            );
            if let Some(reader) = &independent_reader {
                let decoded = std::process::Command::new(reader)
                    .args(["-v", "error", "-xerror", "-i"])
                    .arg(&report.outputs()[0])
                    .args(["-f", "s16le", "-acodec", "pcm_s16le", "pipe:1"])
                    .output()
                    .unwrap();
                assert!(
                    decoded.status.success(),
                    "{target}: {}",
                    String::from_utf8_lossy(&decoded.stderr)
                );
                assert!(decoded.stdout.len() > 40000);
            }
        }
        let plan = Plan::build(&[encoded], "wav", Settings::default(), tools.clone()).unwrap();
        let decoded = execute(&plan, &Arc::new(AtomicBool::new(false)), |_, _, _| {});
        assert!(
            decoded.errors().is_empty(),
            "{target}: {:?}",
            decoded.errors()
        );
        let bytes = std::fs::read(&decoded.outputs()[0]).unwrap();
        assert_eq!(&bytes[..4], b"RIFF");
        assert!(
            bytes.len() > 40000 && bytes.len() < 80000,
            "{target}: unexpected decoded audio size {}",
            bytes.len()
        );
    }
}

fn decode(reader: &Path, source: &Path, args: &[&str]) -> Vec<u8> {
    let result = Process::new(reader)
        .args(["-v", "error", "-xerror", "-i"])
        .arg(source)
        .args(["-fps_mode", "passthrough"])
        .args(args)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    result.stdout
}

#[test]
fn windows_video_encodes_h264_with_optional_audio_and_resize_without_external_engines() {
    let mut tools = Tools::discover();
    let Some(reader) = tools.get(Tool::Ffmpeg).map(Path::to_path_buf) else {
        return;
    };
    tools.0.clear();
    assert!(
        tools.1.h264 && tools.1.aac,
        "Validation machine needs Windows H.264 and AAC encoders"
    );
    let dir = tempfile::tempdir().unwrap();
    for audio in [false, true] {
        let source = dir.path().join(format!("clip-{audio}.avi"));
        let mut fixture = Process::new(&reader);
        fixture.args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc=size=160x96:rate=12",
        ]);
        if audio {
            fixture.args(["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=44100"]);
        }
        let fixture = fixture
            .args([
                "-t",
                "0.75",
                "-c:v",
                "rawvideo",
                "-pix_fmt",
                "bgr24",
                "-c:a",
                "pcm_s16le",
            ])
            .arg(&source)
            .output()
            .unwrap();
        assert!(
            fixture.status.success(),
            "{}",
            String::from_utf8_lossy(&fixture.stderr)
        );
        let original = std::fs::read(&source).unwrap();
        for edge in [None, Some(80)] {
            let plan = Plan::build(
                &[source.clone()],
                "mp4",
                Settings {
                    max_edge: edge,
                    ..Settings::default()
                },
                tools.clone(),
            )
            .unwrap();
            assert_eq!(plan.commands[0].backend, Backend::SystemVideo);
            assert!(plan.tools.0.is_empty());
            let report = execute(&plan, &Arc::new(AtomicBool::new(false)), |_, _, _| {});
            assert!(
                report.errors().is_empty(),
                "audio={audio}, edge={edge:?}: {:?}",
                report.errors()
            );
            let output = report.outputs()[0].clone();
            let probe = reader.with_file_name(format!("ffprobe{}", std::env::consts::EXE_SUFFIX));
            if probe.is_file() {
                let result = Process::new(probe).args(["-v", "error", "-show_entries", "stream=codec_name,codec_type,start_time,duration,nb_frames,width,height:format=duration", "-of", "json"]).arg(&output).output().unwrap();
                assert!(result.status.success());
                let data: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
                let streams = data["streams"].as_array().unwrap();
                let video = streams
                    .iter()
                    .find(|stream| stream["codec_type"] == "video")
                    .unwrap();
                assert_eq!(video["codec_name"], "h264");
                let start: f64 = video["start_time"].as_str().unwrap().parse().unwrap();
                assert!(
                    start.abs() < 0.01,
                    "Video encoder shifted its time origin: {start}"
                );
                if audio {
                    let track = streams
                        .iter()
                        .find(|stream| stream["codec_type"] == "audio")
                        .unwrap();
                    assert_eq!(track["codec_name"], "aac");
                    let audio_start: f64 = track["start_time"].as_str().unwrap().parse().unwrap();
                    assert!(
                        (audio_start - start).abs() < 0.025,
                        "A/V synchronization changed: video={start}, audio={audio_start}"
                    );
                } else {
                    assert_eq!(streams.len(), 1);
                }
                let duration: f64 = data["format"]["duration"]
                    .as_str()
                    .unwrap()
                    .parse()
                    .unwrap();
                assert!(
                    (duration - 0.75).abs() < 0.04,
                    "Video timeline changed: {duration}"
                );
            }
            let pixels = decode(
                &reader,
                &output,
                &[
                    "-map", "0:v:0", "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1",
                ],
            );
            let frame_bytes = if edge.is_some() {
                80 * 48 * 3
            } else {
                160 * 96 * 3
            };
            assert_eq!(
                pixels.len(),
                frame_bytes * 9,
                "Video duration/frame count changed"
            );
            if edge.is_none() {
                let expected = decode(
                    &reader,
                    &source,
                    &[
                        "-map", "0:v:0", "-f", "rawvideo", "-pix_fmt", "rgb24", "pipe:1",
                    ],
                );
                assert_eq!(expected.len(), pixels.len());
                let error = pixels
                    .iter()
                    .zip(&expected)
                    .map(|(a, b)| f64::from(a.abs_diff(*b)))
                    .sum::<f64>()
                    / pixels.len() as f64;
                assert!(error < 16.0, "Unexpected color/orientation error: {error}");
            }
            if audio {
                let audio_bytes = decode(
                    &reader,
                    &output,
                    &[
                        "-map",
                        "0:a:0",
                        "-f",
                        "f32le",
                        "-acodec",
                        "pcm_f32le",
                        "pipe:1",
                    ],
                );
                let samples: Vec<_> = audio_bytes
                    .chunks_exact(4)
                    .map(|bytes| f32::from_le_bytes(bytes.try_into().unwrap()))
                    .collect();
                assert!(
                    samples.len() >= 32000 && samples.len() <= 37000,
                    "Audio duration changed: {}",
                    samples.len()
                );
                let energy = samples
                    .iter()
                    .map(|sample| f64::from(*sample).powi(2))
                    .sum::<f64>()
                    / samples.len() as f64;
                assert!(
                    energy > 0.002 && energy < 0.02,
                    "Missing or corrupt video audio: {energy}"
                );
            }
        }
        assert_eq!(std::fs::read(source).unwrap(), original);
    }
}

#[test]
fn windows_video_rejects_invalid_sources_and_cancelled_jobs_without_leaking_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("invalid.avi");
    std::fs::write(&source, b"not an AVI").unwrap();
    let mut tools = Tools::default();
    tools.1.h264 = true;
    let plan = Plan::build(&[source.clone()], "mp4", Settings::default(), tools).unwrap();
    let report = execute(&plan, &Arc::new(AtomicBool::new(false)), |_, _, _| {});
    assert_eq!(report.errors().len(), 1);
    assert!(report.outputs().is_empty());
    let report = execute(&plan, &Arc::new(AtomicBool::new(true)), |_, _, _| {});
    assert_eq!(report.cancelled(), 1);
    assert!(report.outputs().is_empty());
    assert_eq!(std::fs::read(source).unwrap(), b"not an AVI");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}
