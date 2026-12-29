//! Android collects MediaCodec timings. Desktop and Android share validation and scoring.
use jni::{
    JNIEnv,
    objects::{JClass, JString},
    sys::jstring,
};
use nightjar_policy::decode_bench::{Picture, Settings, assess, recommend};
use serde_json::{Value, json};

fn settings(v: &Value) -> Option<Settings> {
    Settings::parse(
        v["width"].as_str()?,
        v["height"].as_str()?,
        v["hz"].as_str()?,
        v["mbps"].as_str()?,
        v["hdr"].as_bool()?,
    )
}

fn report(v: &Value) -> Option<Value> {
    let s = settings(v)?;
    let mut rows = Vec::new();
    let mut stats = Vec::new();
    for row in v["results"].as_array()?.iter().take(3) {
        let mut row = row.clone();
        let pictures = row.as_object_mut()?.remove("pictures");
        let result = pictures.and_then(|p| {
            let frames = p
                .as_array()?
                .iter()
                .map(|t| {
                    Some(Picture {
                        due_ns: t[0].as_u64()?,
                        sent_ns: t[1].as_u64()?,
                        ready_ns: t[2].as_u64()?,
                    })
                })
                .collect::<Option<Vec<_>>>()?;
            assess(
                s.fps_milli,
                &frames,
                row["elapsed_ns"].as_u64()?,
                row["maximum"].as_f64()?,
            )
        });
        row["stats"] = json!(result);
        stats.push(
            result.zip(
                row["actual_kbps"]
                    .as_u64()
                    .and_then(|n| u32::try_from(n).ok()),
            ),
        );
        rows.push(row);
    }
    Some(json!({"settings":s,"results":rows,"recommended":recommend(s,&stats)}))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeDecodeReport(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
) -> jstring {
    crate::native_api::string(&mut env, &request)
        .and_then(|v| serde_json::from_str(&v).ok())
        .as_ref()
        .and_then(report)
        .and_then(|v| env.new_string(v.to_string()).ok())
        .map_or(std::ptr::null_mut(), |s| s.into_raw())
}

// One worker owns the loop. Java reuses the same sixteen packets in all three passes.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_limelight_nvstream_jni_NightjarJni_nativeDecodeClip(
    mut env: JNIEnv,
    _: JClass,
    request: JString,
    index: i32,
    available: i64,
    packets: jni::objects::JObjectArray,
    progress: jni::objects::JObject,
) -> i32 {
    use nightjar_bench_clip::{ClipError, ClipSpec, Codec, estimate_peak_bytes, generate};
    use std::sync::atomic::{AtomicBool, Ordering};
    let Some(s) = crate::native_api::string(&mut env, &request)
        .and_then(|v| serde_json::from_str(&v).ok())
        .as_ref()
        .and_then(settings)
    else {
        return 0;
    };
    let codec = match index {
        0 => Codec::H264,
        1 => Codec::Hevc,
        2 => Codec::Av1,
        _ => return 0,
    };
    let spec = ClipSpec {
        codec,
        width: s.width,
        height: s.height,
        fps_milli: s.fps_milli,
        bitrate_kbps: s.bitrate_kbps,
        hdr: s.hdr,
    };
    if estimate_peak_bytes(&spec) > available.max(0) as u64 {
        return -1;
    }
    let cancel = AtomicBool::new(false);
    let clip = generate(&spec, &cancel, &mut |p| {
        if !env
            .call_method(&progress, "test", "(I)Z", &[(p.frame as i32).into()])
            .and_then(|v| v.z())
            .unwrap_or(false)
        {
            cancel.store(true, Ordering::Relaxed);
        }
    });
    let clip = match clip {
        Ok(c) => c,
        Err(ClipError::NotEnoughMemory { .. }) => return -1,
        Err(_) => return 0,
    };
    for (i, data) in clip.access_units.iter().enumerate() {
        let Ok(bytes) = env.byte_array_from_slice(data) else {
            return -1;
        };
        if env
            .set_object_array_element(&packets, i as i32, bytes)
            .is_err()
        {
            return 0;
        }
    }
    clip.actual_kbps as i32
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_scores_and_drops_raw_samples() {
        let mut input = json!({"width":"1920","height":"1080","hz":"60","mbps":"20","hdr":false,
 "results":[{"failure":"decoder"},{"actual_kbps":20000,"pictures":[[0,0,1000000]],"elapsed_ns":16666667,"maximum":80.0}]});
        let r = report(&input).unwrap();
        assert_eq!(r["recommended"], 1);
        assert_eq!(r["results"][1]["stats"]["p95_ms"], 1.0);
        assert!(r["results"][1].get("pictures").is_none());
        input["results"][1]["actual_kbps"] = json!(17000);
        assert!(report(&input).unwrap()["recommended"].is_null());
        input["width"] = json!("641");
        assert!(report(&input).is_none());
    }
}
