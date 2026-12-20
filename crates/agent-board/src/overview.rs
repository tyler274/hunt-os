//! Swarm overview ordering and the narrator view projection.
//! Storage owns the rows; this module orders them and projects the narrator subset.
//! The HTML snapshot is a pure render of that subset and does not read the board.

use std::collections::BTreeMap;

use crate::{
    AgentId, AgentState, BoardAgent, BoardClaim, BoardMessage, CoordinatorPlan, GroupStatus,
    NarratorAttention, NarratorAttentionKind, NarratorFeedbackAck, NarratorPhase, NarratorRef,
    NarratorSeverity, NarratorShort, NarratorTextItem, NarratorThread, NarratorView,
    NarratorWorkstream, NarratorWorkstreamState, Overview, OverviewGroup, Seq, Task, TaskStatus,
};

/// Groups by ascending position, then id. Artifacts stay in the order given,
/// which the store fills oldest-first. The coordinator plan is carried as stored.
pub fn assemble(
    goal: Option<String>,
    mut groups: Vec<OverviewGroup>,
    artifacts: Vec<crate::Artifact>,
    plan: Option<CoordinatorPlan>,
) -> Overview {
    groups.sort_by(|left, right| {
        left.position
            .cmp(&right.position)
            .then_with(|| left.id.as_str().cmp(right.id.as_str()))
    });
    Overview {
        goal,
        groups,
        artifacts,
        plan,
    }
}

/// Project the sourced narrator `view.json` subset from an overview export.
/// The projection does not read or write the board.
pub fn project_narrator_view(
    overview: &Overview,
    tasks: &[Task],
    stale_claims: &[BoardClaim],
    agents: &[BoardAgent],
    messages: &[BoardMessage],
    as_of_seq: Option<Seq>,
    updated_at_secs: i64,
) -> NarratorView {
    let now = roster_now(agents, tasks);
    let feedback_ack = feedback_ack(messages);
    let milestones = milestones(tasks, &overview.groups);
    let risks = risks(tasks, &overview.groups, stale_claims);
    let goal = overview
        .goal
        .as_deref()
        .map(str::trim)
        .filter(|goal| !goal.is_empty())
        .or_else(|| {
            overview
                .plan
                .as_ref()
                .map(|plan| match plan.goal.line.trim() {
                    "" => plan.goal.title.trim(),
                    line => line,
                })
                .filter(|line| !line.is_empty())
        });
    let Some(goal) = goal else {
        return NarratorView {
            version: 1,
            as_of_seq,
            updated_at: format_iso8601_utc(updated_at_secs),
            headline: "No goal set.".to_owned(),
            phase: None,
            attention: Vec::new(),
            workstreams: Vec::new(),
            milestones,
            risks,
            threads: Vec::new(),
            now,
            feedback_ack,
        };
    };

    let phase = current_phase(&overview.groups);
    let headline = match &phase {
        Some(phase) => format!("{goal}; phase: {}", phase.label),
        None => goal.to_owned(),
    };
    let attention = attention_items(tasks, stale_claims);
    let workstreams = workstreams(overview);
    let threads = narrator_threads(overview, &workstreams, &attention);
    NarratorView {
        version: 1,
        as_of_seq,
        updated_at: format_iso8601_utc(updated_at_secs),
        headline,
        phase,
        attention,
        workstreams,
        milestones,
        risks,
        threads,
        now,
        feedback_ack,
    }
}

/// Render the sourced narrator `view.html` snapshot from a projected view.
/// Facts stay in the embedded JSON; static markup holds labels only.
/// The page calls `narrator.onData` when the frame bootstrap is present and
/// otherwise reads `#narrator-data`. The render does not read or write the board.
pub fn render_narrator_html(view: &NarratorView) -> String {
    let mut html = String::from(NARRATOR_HTML_PREFIX);
    html.push_str(&narrator_view_json(view));
    html.push_str(NARRATOR_HTML_SUFFIX);
    html
}

const NARRATOR_HTML_PREFIX: &str = r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; font-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; form-action 'none'; base-uri 'none'">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>Overview</title>
<style>
:root { color-scheme: light dark; }
html, body { margin: 0; background: var(--background); color: var(--foreground); }
body { max-width: 360px; font: 14px/1.4 system-ui, sans-serif; }
main { display: flex; flex-direction: column; gap: 12px; padding: 12px; }
h1, h2 { margin: 0; font-size: 12px; font-weight: 600; color: var(--muted-foreground); }
#headline { margin: 0; font-size: 16px; }
#phase { margin: 0; color: var(--muted-foreground); }
.card { background: var(--card); border: 1px solid var(--border); border-radius: 8px; padding: 8px; }
.card[data-narrator-id] { cursor: pointer; }
.kind { color: var(--primary); font-size: 12px; }
.title { margin: 0; }
.why, .note, .owners { margin: 4px 0 0; color: var(--muted-foreground); }
</style>
</head>
<body>
<main>
<section>
<h1>Headline</h1>
<p id="headline"></p>
</section>
<section>
<h1>Phase</h1>
<p id="phase"></p>
</section>
<section>
<h1>Attention</h1>
<div id="attention"></div>
</section>
<section>
<h1>Workstreams</h1>
<div id="workstreams"></div>
</section>
</main>
<script type="application/json" id="narrator-data">"#;

const NARRATOR_HTML_SUFFIX: &str = r#"</script>
<script>
(function () {
  function text(el, value) { el.textContent = value == null ? "" : String(value); }
  function clear(el) { while (el.firstChild) el.removeChild(el.firstChild); }
  function ownersOf(item) {
    return (item.owners || []).map(function (owner) { return String(owner); }).join(", ");
  }
  function memberOf(item) {
    var refs = item.refs || [];
    for (var i = 0; i < refs.length; i++) {
      if (refs[i] && refs[i].member) return String(refs[i].member);
    }
    return (item.owners && item.owners[0]) ? String(item.owners[0]) : "";
  }
  function bindNav(el, member) {
    if (!member) return;
    el.addEventListener("click", function () {
      if (window.narrator && typeof narrator.navigate === "function") {
        narrator.navigate({ type: "open_conv", target: member });
      }
    });
  }
  function card(item, extra) {
    var el = document.createElement("article");
    el.className = "card";
    if (item.id) el.setAttribute("data-narrator-id", String(item.id));
    extra(el);
    bindNav(el, memberOf(item));
    return el;
  }
  function render(view) {
    view = view || {};
    text(document.getElementById("headline"), view.headline || "");
    var phase = view.phase;
    text(document.getElementById("phase"), phase ? (phase.label + " (" + phase.index + "/" + phase.total + ")") : "");
    var attention = document.getElementById("attention");
    var workstreams = document.getElementById("workstreams");
    clear(attention);
    clear(workstreams);
    (view.attention || []).forEach(function (item) {
      attention.appendChild(card(item, function (el) {
        var kind = document.createElement("div");
        kind.className = "kind";
        text(kind, item.kind || "");
        var title = document.createElement("p");
        title.className = "title";
        text(title, item.title || "");
        var why = document.createElement("p");
        why.className = "why";
        text(why, item.why || "");
        el.appendChild(kind);
        el.appendChild(title);
        el.appendChild(why);
      }));
    });
    (view.workstreams || []).forEach(function (item) {
      workstreams.appendChild(card(item, function (el) {
        var title = document.createElement("p");
        title.className = "title";
        text(title, item.title || "");
        var state = document.createElement("div");
        state.className = "kind";
        text(state, item.state || "");
        var note = document.createElement("p");
        note.className = "note";
        text(note, item.note || "");
        var owners = document.createElement("p");
        owners.className = "owners";
        text(owners, ownersOf(item));
        el.appendChild(title);
        el.appendChild(state);
        el.appendChild(note);
        el.appendChild(owners);
      }));
    });
  }
  function embedded() {
    var el = document.getElementById("narrator-data");
    try { return JSON.parse(el ? el.textContent : "null"); } catch (err) { return null; }
  }
  if (window.narrator && typeof narrator.onData === "function") {
    narrator.onData(function (view) { render(view); });
  } else {
    render(embedded());
  }
})();
</script>
</body>
</html>
"#;

fn narrator_view_json(view: &NarratorView) -> String {
    let mut out = String::from("{\"version\":");
    out.push_str(&view.version.to_string());
    if let Some(seq) = view.as_of_seq {
        out.push_str(",\"as_of_seq\":");
        out.push_str(&seq.get().to_string());
    }
    out.push_str(",\"updated_at\":");
    push_json_string(&mut out, &view.updated_at);
    out.push_str(",\"headline\":");
    push_json_string(&mut out, &view.headline);
    if let Some(phase) = &view.phase {
        out.push_str(",\"phase\":{\"label\":");
        push_json_string(&mut out, &phase.label);
        out.push_str(",\"index\":");
        out.push_str(&phase.index.to_string());
        out.push_str(",\"total\":");
        out.push_str(&phase.total.to_string());
        out.push('}');
    }
    out.push_str(",\"attention\":[");
    for (index, item) in view.attention.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str("{\"id\":");
        push_json_string(&mut out, &item.id);
        out.push_str(",\"kind\":");
        push_json_string(&mut out, attention_kind_name(item.kind));
        out.push_str(",\"severity\":");
        push_json_string(&mut out, severity_name(item.severity));
        out.push_str(",\"title\":");
        push_json_string(&mut out, &item.title);
        out.push_str(",\"why\":");
        push_json_string(&mut out, &item.why);
        out.push_str(",\"refs\":");
        push_refs(&mut out, &item.refs);
        if let Some(short) = &item.short {
            out.push_str(",\"short\":");
            push_short(&mut out, short);
        }
        out.push('}');
    }
    out.push_str("],\"workstreams\":[");
    for (index, item) in view.workstreams.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str("{\"id\":");
        push_json_string(&mut out, &item.id);
        out.push_str(",\"title\":");
        push_json_string(&mut out, &item.title);
        out.push_str(",\"owners\":[");
        for (owner_index, owner) in item.owners.iter().enumerate() {
            if owner_index > 0 {
                out.push(',');
            }
            push_json_string(&mut out, owner.as_str());
        }
        out.push_str("],\"state\":");
        push_json_string(&mut out, workstream_state_name(item.state));
        out.push_str(",\"note\":");
        push_json_string(&mut out, &item.note);
        out.push_str(",\"refs\":");
        push_refs(&mut out, &item.refs);
        if let Some(short) = &item.short {
            out.push_str(",\"short\":");
            push_short(&mut out, short);
        }
        out.push('}');
    }
    out.push_str("],\"milestones\":");
    push_text_items(&mut out, &view.milestones);
    out.push_str(",\"risks\":");
    push_text_items(&mut out, &view.risks);
    out.push_str(",\"threads\":[");
    for (index, thread) in view.threads.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str("{\"id\":");
        push_json_string(&mut out, &thread.id);
        out.push_str(",\"title\":");
        push_json_string(&mut out, &thread.title);
        out.push_str(",\"goal\":");
        push_json_string(&mut out, &thread.goal);
        out.push_str(",\"now\":");
        push_json_string(&mut out, &thread.now);
        out.push_str(",\"state\":");
        push_json_string(&mut out, &thread.state);
        out.push_str(",\"workstreams\":[");
        for (ws_index, id) in thread.workstreams.iter().enumerate() {
            if ws_index > 0 {
                out.push(',');
            }
            push_json_string(&mut out, id);
        }
        out.push_str("],\"attention\":[");
        for (att_index, id) in thread.attention.iter().enumerate() {
            if att_index > 0 {
                out.push(',');
            }
            push_json_string(&mut out, id);
        }
        out.push_str("]}");
    }
    out.push_str("],\"now\":{");
    for (index, (name, status)) in view.now.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        push_json_string(&mut out, name);
        out.push(':');
        push_json_string(&mut out, status);
    }
    out.push('}');
    if let Some(ack) = &view.feedback_ack {
        out.push_str(",\"feedback_ack\":{");
        if let Some(seq) = ack.through_seq {
            out.push_str("\"through_seq\":");
            out.push_str(&seq.get().to_string());
            out.push(',');
        }
        out.push_str("\"text\":");
        push_json_string(&mut out, &ack.text);
        out.push('}');
    }
    out.push('}');
    out
}

fn push_short(out: &mut String, short: &NarratorShort) {
    out.push_str("{\"title\":");
    push_json_string(out, &short.title);
    out.push_str(",\"line\":");
    push_json_string(out, &short.line);
    out.push('}');
}

fn push_text_items(out: &mut String, items: &[NarratorTextItem]) {
    out.push('[');
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str("{\"id\":");
        push_json_string(out, &item.id);
        out.push_str(",\"text\":");
        push_json_string(out, &item.text);
        out.push_str(",\"refs\":");
        push_refs(out, &item.refs);
        out.push('}');
    }
    out.push(']');
}

fn push_refs(out: &mut String, refs: &[NarratorRef]) {
    out.push('[');
    for (index, item) in refs.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push('{');
        let mut wrote = false;
        if let Some(seq) = item.seq {
            out.push_str("\"seq\":");
            out.push_str(&seq.get().to_string());
            wrote = true;
        }
        if let Some(member) = &item.member {
            if wrote {
                out.push(',');
            }
            out.push_str("\"member\":");
            push_json_string(out, member.as_str());
        }
        out.push('}');
    }
    out.push(']');
}

fn attention_kind_name(kind: NarratorAttentionKind) -> &'static str {
    match kind {
        NarratorAttentionKind::Decision => "decision",
        NarratorAttentionKind::Failure => "failure",
        NarratorAttentionKind::Review => "review",
        NarratorAttentionKind::Stuck => "stuck",
        NarratorAttentionKind::Quota => "quota",
        NarratorAttentionKind::Error => "error",
        NarratorAttentionKind::Fyi => "fyi",
    }
}

fn severity_name(severity: NarratorSeverity) -> &'static str {
    match severity {
        NarratorSeverity::High => "high",
        NarratorSeverity::Med => "med",
        NarratorSeverity::Low => "low",
    }
}

fn workstream_state_name(state: NarratorWorkstreamState) -> &'static str {
    match state {
        NarratorWorkstreamState::Queued => "queued",
        NarratorWorkstreamState::Active => "active",
        NarratorWorkstreamState::Blocked => "blocked",
        NarratorWorkstreamState::Review => "review",
        NarratorWorkstreamState::Done => "done",
        NarratorWorkstreamState::Failed => "failed",
    }
}

fn push_json_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                out.push_str("\\u");
                out.push_str(&format!("{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// UTC timestamp `YYYY-MM-DDTHH:MM:SSZ` from Unix seconds, without a date crate.
pub fn format_iso8601_utc(secs: i64) -> String {
    let secs = secs.max(0);
    let days = secs / 86_400;
    let tod = secs % 86_400;
    let hour = tod / 3_600;
    let min = (tod % 3_600) / 60;
    let sec = tod % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
}

/// Howard Hinnant's civil-from-days, with day 0 at 1970-01-01.
fn civil_from_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let year = i64::from(yoe) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    (year as i32, month, day)
}

fn current_phase(groups: &[OverviewGroup]) -> Option<NarratorPhase> {
    if groups.is_empty() {
        return None;
    }
    let index = groups
        .iter()
        .position(|group| group.status == GroupStatus::Active)
        .or_else(|| {
            groups.iter().position(|group| {
                matches!(group.status, GroupStatus::Blocked | GroupStatus::Pending)
            })
        })
        .unwrap_or(groups.len() - 1);
    let group = &groups[index];
    Some(NarratorPhase {
        label: group.title.clone(),
        index: (index as u32) + 1,
        total: groups.len() as u32,
    })
}

fn workstreams(overview: &Overview) -> Vec<NarratorWorkstream> {
    let mut used = Vec::new();
    let mut items = Vec::new();
    if let Some(plan) = overview
        .plan
        .as_ref()
        .filter(|_| overview.groups.is_empty())
    {
        for (name, description) in &plan.tasks {
            let Ok(owner) = AgentId::parse(name) else {
                continue;
            };
            let Some(id) = stable_id("ws-plan-", name, &mut used) else {
                continue;
            };
            let title = match description.trim() {
                "" => name.as_str(),
                title => title,
            };
            items.push(NarratorWorkstream {
                id,
                title: title.to_owned(),
                owners: vec![owner],
                state: NarratorWorkstreamState::Queued,
                note: "Planned".to_owned(),
                refs: Vec::new(),
                short: Some(short_copy(title, "Planned")),
            });
        }
    }
    for group in &overview.groups {
        let Some(owner) = group.owner.as_ref() else {
            continue;
        };
        let Some(id) = stable_id("ws-", group.id.as_str(), &mut used) else {
            continue;
        };
        let note = group.summary.clone();
        items.push(NarratorWorkstream {
            id,
            title: group.title.clone(),
            owners: vec![owner.clone()],
            state: workstream_state(group.status),
            note: note.clone(),
            refs: vec![member_ref(owner)],
            short: Some(short_copy(&group.title, &note)),
        });
    }
    items
}

fn workstream_state(status: GroupStatus) -> NarratorWorkstreamState {
    match status {
        GroupStatus::Pending => NarratorWorkstreamState::Queued,
        GroupStatus::Active => NarratorWorkstreamState::Active,
        GroupStatus::Blocked => NarratorWorkstreamState::Blocked,
        GroupStatus::Done => NarratorWorkstreamState::Done,
    }
}

fn attention_items(tasks: &[Task], stale_claims: &[BoardClaim]) -> Vec<NarratorAttention> {
    let mut used = Vec::new();
    let mut failures = Vec::new();
    let mut stuck = Vec::new();
    for task in tasks {
        let Some(owner) = task.owner.as_ref() else {
            continue;
        };
        match task.status {
            TaskStatus::Failed => {
                if let Some(item) = task_attention(
                    task,
                    owner,
                    NarratorAttentionKind::Failure,
                    NarratorSeverity::High,
                    "failed task",
                    &mut used,
                ) {
                    failures.push(item);
                }
            }
            TaskStatus::Blocked => {
                if let Some(item) = task_attention(
                    task,
                    owner,
                    NarratorAttentionKind::Stuck,
                    NarratorSeverity::Med,
                    "blocked task",
                    &mut used,
                ) {
                    stuck.push(item);
                }
            }
            TaskStatus::Pending
            | TaskStatus::InProgress
            | TaskStatus::Done
            | TaskStatus::Canceled => {}
        }
    }
    for claim in stale_claims {
        let Some(id) = stable_id("att-claim-", claim.resource.as_str(), &mut used) else {
            continue;
        };
        let title = claim.resource.as_str().to_owned();
        stuck.push(NarratorAttention {
            id,
            kind: NarratorAttentionKind::Stuck,
            severity: NarratorSeverity::Med,
            title: title.clone(),
            why: "stale claim".to_owned(),
            refs: vec![member_ref(&claim.agent)],
            short: Some(short_copy(&title, "stale claim")),
        });
    }
    failures.extend(stuck);
    failures
}

fn task_attention(
    task: &Task,
    owner: &AgentId,
    kind: NarratorAttentionKind,
    severity: NarratorSeverity,
    why: &str,
    used: &mut Vec<String>,
) -> Option<NarratorAttention> {
    let id = stable_id("att-task-", task.id.as_str(), used)?;
    Some(NarratorAttention {
        id,
        kind,
        severity,
        title: task.title.clone(),
        why: why.to_owned(),
        refs: vec![member_ref(owner)],
        short: Some(short_copy(&task.title, why)),
    })
}

fn milestones(tasks: &[Task], groups: &[OverviewGroup]) -> Vec<NarratorTextItem> {
    let mut used = Vec::new();
    let mut items = Vec::new();
    for task in tasks {
        if items.len() >= 30 {
            break;
        }
        if task.status != TaskStatus::Done {
            continue;
        }
        let Some(owner) = task.owner.as_ref() else {
            continue;
        };
        let Some(id) = stable_id("m-task-", task.id.as_str(), &mut used) else {
            continue;
        };
        items.push(NarratorTextItem {
            id,
            text: clamp_chars(&task.title, 300),
            refs: vec![member_ref(owner)],
        });
    }
    for group in groups {
        if items.len() >= 30 {
            break;
        }
        if group.status != GroupStatus::Done {
            continue;
        }
        let Some(owner) = group.owner.as_ref() else {
            continue;
        };
        let Some(id) = stable_id("m-group-", group.id.as_str(), &mut used) else {
            continue;
        };
        items.push(NarratorTextItem {
            id,
            text: clamp_chars(&group.title, 300),
            refs: vec![member_ref(owner)],
        });
    }
    items
}

fn risks(
    tasks: &[Task],
    groups: &[OverviewGroup],
    stale_claims: &[BoardClaim],
) -> Vec<NarratorTextItem> {
    let mut used = Vec::new();
    let mut items = Vec::new();
    for task in tasks {
        if items.len() >= 30 {
            break;
        }
        let Some(owner) = task.owner.as_ref() else {
            continue;
        };
        let text = match task.status {
            TaskStatus::Failed => format!("{} failed", task.title),
            TaskStatus::Blocked => format!("{} blocked", task.title),
            TaskStatus::Pending
            | TaskStatus::InProgress
            | TaskStatus::Done
            | TaskStatus::Canceled => continue,
        };
        let Some(id) = stable_id("r-task-", task.id.as_str(), &mut used) else {
            continue;
        };
        items.push(NarratorTextItem {
            id,
            text: clamp_chars(&text, 300),
            refs: vec![member_ref(owner)],
        });
    }
    for group in groups {
        if items.len() >= 30 {
            break;
        }
        if group.status != GroupStatus::Blocked {
            continue;
        }
        let Some(owner) = group.owner.as_ref() else {
            continue;
        };
        let Some(id) = stable_id("r-group-", group.id.as_str(), &mut used) else {
            continue;
        };
        items.push(NarratorTextItem {
            id,
            text: clamp_chars(&format!("{} blocked", group.title), 300),
            refs: vec![member_ref(owner)],
        });
    }
    for claim in stale_claims {
        if items.len() >= 30 {
            break;
        }
        let Some(id) = stable_id("r-claim-", claim.resource.as_str(), &mut used) else {
            continue;
        };
        items.push(NarratorTextItem {
            id,
            text: clamp_chars(&format!("stale claim {}", claim.resource.as_str()), 300),
            refs: vec![member_ref(&claim.agent)],
        });
    }
    items
}

fn narrator_threads(
    overview: &Overview,
    workstreams: &[NarratorWorkstream],
    attention: &[NarratorAttention],
) -> Vec<NarratorThread> {
    let required_attention: Vec<&NarratorAttention> = attention
        .iter()
        .filter(|item| item.kind != NarratorAttentionKind::Fyi)
        .collect();
    if workstreams.is_empty() && required_attention.is_empty() {
        return Vec::new();
    }
    if let Some(threads) = plan_threads(overview, workstreams, &required_attention) {
        return threads;
    }
    group_threads(overview, workstreams, &required_attention)
}

fn plan_threads(
    overview: &Overview,
    workstreams: &[NarratorWorkstream],
    attention: &[&NarratorAttention],
) -> Option<Vec<NarratorThread>> {
    let plan = overview.plan.as_ref()?;
    if plan.threads.is_empty() {
        return None;
    }
    let mut used = Vec::new();
    let mut claimed = Vec::new();
    let mut threads = Vec::new();
    for plan_thread in &plan.threads {
        let named: Vec<&NarratorWorkstream> = workstreams
            .iter()
            .filter(|workstream| {
                workstream
                    .owners
                    .iter()
                    .any(|owner| plan_thread.tasks.iter().any(|task| task == owner.as_str()))
            })
            .filter(|workstream| !claimed.iter().any(|id| id == &workstream.id))
            .collect();
        if named.is_empty() {
            continue;
        }
        let ids: Vec<String> = named.iter().map(|item| item.id.clone()).collect();
        claimed.extend(ids.iter().cloned());
        let raw = if plan_thread.id.is_empty() {
            plan_thread.title.as_str()
        } else {
            plan_thread.id.as_str()
        };
        let id = thread_id(raw, &mut used)?;
        threads.push(NarratorThread {
            id,
            title: clamp_words(&plan_thread.title, 4),
            goal: clamp_words(&plan_thread.goal, 10),
            now: thread_now(&named),
            state: String::new(),
            workstreams: ids,
            attention: Vec::new(),
        });
    }
    if threads.is_empty() {
        return None;
    }
    let leftover: Vec<String> = workstreams
        .iter()
        .filter(|item| !claimed.iter().any(|id| id == &item.id))
        .map(|item| item.id.clone())
        .collect();
    if !leftover.is_empty() {
        let named: Vec<&NarratorWorkstream> = workstreams
            .iter()
            .filter(|item| leftover.iter().any(|id| id == &item.id))
            .collect();
        let id = stable_id("t-", "other", &mut used)?;
        threads.push(NarratorThread {
            id,
            title: "Other".to_owned(),
            goal: String::new(),
            now: thread_now(&named),
            state: String::new(),
            workstreams: leftover,
            attention: Vec::new(),
        });
    }
    assign_attention(&mut threads, workstreams, attention);
    Some(threads)
}

fn group_threads(
    overview: &Overview,
    workstreams: &[NarratorWorkstream],
    attention: &[&NarratorAttention],
) -> Vec<NarratorThread> {
    let mut used = Vec::new();
    let mut threads = Vec::new();
    let mut claimed = Vec::new();
    for group in &overview.groups {
        let Some(owner) = group.owner.as_ref() else {
            continue;
        };
        let Some(workstream) = workstreams.iter().find(|item| {
            !claimed.iter().any(|id| id == &item.id)
                && item.title == group.title
                && item.owners.iter().any(|item_owner| item_owner == owner)
        }) else {
            continue;
        };
        let Some(id) = stable_id("t-", group.id.as_str(), &mut used) else {
            continue;
        };
        claimed.push(workstream.id.clone());
        threads.push(NarratorThread {
            id,
            title: clamp_words(&workstream.title, 4),
            goal: clamp_words(&workstream.note, 10),
            now: thread_now(&[workstream]),
            state: String::new(),
            workstreams: vec![workstream.id.clone()],
            attention: Vec::new(),
        });
    }
    for workstream in workstreams {
        if claimed.iter().any(|id| id == &workstream.id) {
            continue;
        }
        let Some(id) = stable_id("t-", workstream.id.as_str(), &mut used) else {
            continue;
        };
        claimed.push(workstream.id.clone());
        threads.push(NarratorThread {
            id,
            title: clamp_words(&workstream.title, 4),
            goal: clamp_words(&workstream.note, 10),
            now: thread_now(&[workstream]),
            state: String::new(),
            workstreams: vec![workstream.id.clone()],
            attention: Vec::new(),
        });
    }
    if threads.is_empty() && !attention.is_empty() {
        if let Some(id) = stable_id("t-", "work", &mut used) {
            threads.push(NarratorThread {
                id,
                title: "Work".to_owned(),
                goal: String::new(),
                now: String::new(),
                state: String::new(),
                workstreams: Vec::new(),
                attention: Vec::new(),
            });
        }
    }
    assign_attention(&mut threads, workstreams, attention);
    threads
}

fn assign_attention(
    threads: &mut [NarratorThread],
    workstreams: &[NarratorWorkstream],
    attention: &[&NarratorAttention],
) {
    if threads.is_empty() {
        return;
    }
    for item in attention {
        let member = item.refs.iter().find_map(|item| item.member.as_ref());
        let index = member
            .and_then(|member| {
                threads.iter().position(|thread| {
                    thread.workstreams.iter().any(|id| {
                        workstreams.iter().any(|workstream| {
                            workstream.id == *id
                                && workstream.owners.iter().any(|owner| owner == member)
                        })
                    })
                })
            })
            .unwrap_or(0);
        threads[index].attention.push(item.id.clone());
    }
}

fn thread_now(workstreams: &[&NarratorWorkstream]) -> String {
    let Some(first) = workstreams.first() else {
        return String::new();
    };
    match first.state {
        NarratorWorkstreamState::Done => clamp_words(
            if first.note.is_empty() {
                &first.title
            } else {
                &first.note
            },
            8,
        ),
        NarratorWorkstreamState::Blocked => clamp_words("Blocked on this work", 8),
        NarratorWorkstreamState::Queued => clamp_words("Waiting to start", 8),
        NarratorWorkstreamState::Failed => clamp_words("This work failed", 8),
        NarratorWorkstreamState::Active | NarratorWorkstreamState::Review => {
            clamp_words(&first.title, 8)
        }
    }
}

fn roster_now(agents: &[BoardAgent], tasks: &[Task]) -> BTreeMap<String, String> {
    let mut now = BTreeMap::new();
    for agent in agents {
        now.insert(
            agent.agent.as_str().to_owned(),
            clamp_chars(&member_now(agent, tasks), 48),
        );
    }
    now
}

fn member_now(agent: &BoardAgent, tasks: &[Task]) -> String {
    if agent.state == AgentState::Killed {
        return "Retired".to_owned();
    }
    if let Some(task) = tasks.iter().find(|task| {
        task.owner.as_ref() == Some(&agent.agent)
            && matches!(task.status, TaskStatus::InProgress | TaskStatus::Blocked)
    }) {
        return clamp_words(&task.title, 5);
    }
    match agent.state {
        AgentState::Active => "Working".to_owned(),
        AgentState::Waiting => "Waiting".to_owned(),
        AgentState::Stopped => "Stopped".to_owned(),
        AgentState::Killed => "Retired".to_owned(),
    }
}

fn feedback_ack(messages: &[BoardMessage]) -> Option<NarratorFeedbackAck> {
    messages.iter().rev().find_map(|message| {
        if message.sender_role.as_deref() != Some("coordinator") {
            return None;
        }
        let body = &message.body;
        let text = body
            .strip_prefix("@narrator user feedback (default):")
            .or_else(|| body.strip_prefix("@narrator user feedback:"))?;
        let text = text.trim();
        let ack = if text.is_empty() {
            format!("Couldn't read #{} as UI feedback", message.seq.get())
        } else {
            clamp_chars(text, 300)
        };
        Some(NarratorFeedbackAck {
            through_seq: Some(message.seq),
            text: ack,
        })
    })
}

fn short_copy(title: &str, line: &str) -> NarratorShort {
    let mut short_title = clamp_words(title, 6);
    if short_title.ends_with('.') {
        short_title.pop();
    }
    if short_title.is_empty() {
        short_title = "Work item".to_owned();
    }
    let short_line = {
        let line = clamp_words(line, 10);
        if line.is_empty() {
            clamp_words(title, 10)
        } else {
            line
        }
    };
    NarratorShort {
        title: clamp_chars(&short_title, 60),
        line: clamp_chars(&short_line, 90),
    }
}

fn thread_id(raw: &str, used: &mut Vec<String>) -> Option<String> {
    let trimmed = raw.strip_prefix("t-").unwrap_or(raw);
    stable_id("t-", trimmed, used)
}

fn clamp_words(value: &str, max_words: usize) -> String {
    value
        .split_whitespace()
        .take(max_words)
        .collect::<Vec<_>>()
        .join(" ")
}

fn clamp_chars(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        return value.to_owned();
    }
    value.chars().take(max).collect()
}

fn member_ref(member: &AgentId) -> NarratorRef {
    NarratorRef {
        seq: None,
        member: Some(member.clone()),
    }
}

/// Stable id in `^[a-z0-9-]{1,40}$`. Returns `None` when the source cannot form one.
fn stable_id(prefix: &str, raw: &str, used: &mut Vec<String>) -> Option<String> {
    let mut slug = String::new();
    for ch in raw.chars() {
        let mapped = if ch.is_ascii_alphanumeric() {
            ch.to_ascii_lowercase()
        } else {
            '-'
        };
        if mapped == '-' && (slug.is_empty() || slug.ends_with('-')) {
            continue;
        }
        slug.push(mapped);
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() && !raw.is_empty() {
        // FNV-1a keeps punctuation-only IDs stable when group order changes.
        let hash = raw.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
        });
        slug = format!("id-{hash:016x}");
    }
    let budget = 40usize.saturating_sub(prefix.len());
    if slug.len() > budget {
        slug.truncate(budget);
        while slug.ends_with('-') {
            slug.pop();
        }
    }
    if slug.is_empty() {
        return None;
    }
    let base = format!("{prefix}{slug}");
    if !used.iter().any(|id| id == &base) && narrator_id_ok(&base) {
        used.push(base.clone());
        return Some(base);
    }
    for n in 2..100 {
        let suffix = format!("-{n}");
        let keep = 40usize.saturating_sub(suffix.len());
        let mut candidate = base.clone();
        if candidate.len() > keep {
            candidate.truncate(keep);
            while candidate.ends_with('-') {
                candidate.pop();
            }
        }
        candidate.push_str(&suffix);
        if narrator_id_ok(&candidate) && !used.iter().any(|id| id == &candidate) {
            used.push(candidate.clone());
            return Some(candidate);
        }
    }
    None
}

fn narrator_id_ok(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 40
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || *byte == b'-')
}
