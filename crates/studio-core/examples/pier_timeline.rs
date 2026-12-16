//! Print the exact studio plan for the opt-in North Pier round trip. No I/O to
//! Unity, project paths or services. The Python driver owns the marked fixture.
use studio_core::cutscene;

fn main() -> anyhow::Result<()> {
    let script = cutscene::parse(include_str!(
        "../../../tools/editor-lab/storyboard/MagsPierCues.toml"
    ))?;
    let plan = cutscene::plan(&script, "MagsPierCues")?;
    let mut times = cutscene::preview_times(&plan, 0);
    times.extend(plan.audio.iter().map(|a| (a.time, a.shot.clone())));
    times.sort_by(|a, b| a.0.total_cmp(&b.0));
    let frames: Vec<_> = times
        .into_iter()
        .map(|(t, shot)| serde_json::json!({"t": t, "shot": shot}))
        .collect();
    let request = serde_json::json!({"plan": plan, "times": frames});
    println!("{}", serde_json::to_string_pretty(&request)?);
    Ok(())
}
