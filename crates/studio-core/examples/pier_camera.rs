//! Feed the native camera replay's saved shot list to the product planner.
//! Output is only consumed by the isolated Editor readback fixture.
use anyhow::ensure;
use std::io::{self, Read};
use studio_core::cutscene::{self, CameraKey};

fn main() -> anyhow::Result<()> {
    let mut text = String::new();
    io::stdin().take(65537).read_to_string(&mut text)?;
    ensure!(
        text.len() <= 65536,
        "Expected the small camera replay fixture"
    );
    let script = cutscene::parse(&text)?;
    ensure!(
        script.name == "pier-lights"
            && script.scene.is_none()
            && script
                .shots
                .iter()
                .map(|s| s.id.as_str())
                .eq(["approach", "beacon", "return"]),
        "Expected the unmodified three-shot North Pier camera replay"
    );
    let plan = cutscene::plan(&script, "pier-lights")?;
    let shot = &plan.shots[0];
    ensure!(
        shot.camera.subject.as_deref() == Some("Pier Lantern")
            && shot.camera.keys
                == [
                    CameraKey {
                        t: 0.0,
                        offset: [0.0, 2.5, 10.0]
                    },
                    CameraKey {
                        t: 1.233,
                        offset: [0.1, 2.4, 10.1]
                    },
                    CameraKey {
                        t: 2.4,
                        offset: [0.0, 2.5, 10.0]
                    }
                ],
        "Missing the authored and retimed camera key"
    );
    println!("{}", serde_json::json!({"plan": plan, "save": false}));
    Ok(())
}
