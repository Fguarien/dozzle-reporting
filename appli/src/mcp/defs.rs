//! Catalogue des 27 outils MCP : noms, descriptions et paramètres de l'ancien TS (`src/mcp/tools.ts`).
//! Fichier GÉNÉRÉ depuis le `tools/list` de l'ancien code exécuté ; le cas `proto-liste` de l'oracle compare les octets du `tools/list` calculé.

use super::zod::{Outil, Param, Ty};
use crate::jsjson::J;

pub fn catalogue() -> Vec<Outil> {
    vec![
        Outil {
            nom: r##"history_get_events"##,
            desc: r##"Get stored container lifecycle events (start, die, destroy, rename, pause, unpause, health_status). Unlike Dozzle Cloud, every container is recorded, no subscription needed. This is the tool for "when did X go offline / stop / die / restart": the answer is an event row with a timestamp. Call it with just container_name and let the default window (7 days) work. Optional filters: after/before (ISO or relative like 6h, 2d), host_name, level (info|warning|error), event_name."##,
            destructif: false,
            params: vec![
                Param::new(r##"container_name"##, Ty::Str).opt(),
                Param::new(r##"host_name"##, Ty::Str).desc(r##"Host name (as shown by rpc_list_hosts) to disambiguate."##).opt(),
                Param::new(r##"level"##, Ty::Enum(&[r##"info"##, r##"warning"##, r##"error"##])).opt(),
                Param::new(r##"event_name"##, Ty::Str).opt(),
                Param::new(r##"after"##, Ty::Str).opt(),
                Param::new(r##"before"##, Ty::Str).opt(),
                Param::new(r##"limit"##, Ty::Int).defaut(J::Num(100.0)).bornes(1.0, 500.0),
            ],
        },
        Outil {
            nom: r##"metrics_container_stats"##,
            desc: r##"Actual container resource usage — CPU, memory, network and disk — sampled every second by Dozzle and stored in 30 s buckets for every container, whether or not anything alerted. Use for 'which container uses the most CPU/memory', 'how much memory does X use', 'is anything maxed out'. One line per container: average and peak CPU, average and peak memory (bytes and % of limit), average network and disk throughput over the window. Defaults to the last hour, all containers, ranked by CPU. Retention is RETENTION_DAYS (default 30)."##,
            destructif: false,
            params: vec![
                Param::new(r##"window_hours"##, Ty::Num).defaut(J::Num(1.0)).bornes(0.05, 2160.0),
                Param::new(r##"container_name"##, Ty::Str).opt(),
                Param::new(r##"host_name"##, Ty::Str).desc(r##"Host name (as shown by rpc_list_hosts) to disambiguate."##).opt(),
                Param::new(r##"sort_by"##, Ty::Enum(&[r##"cpu"##, r##"memory"##, r##"network"##, r##"disk"##])).defaut(J::Str(r##"cpu"##.into())),
                Param::new(r##"limit"##, Ty::Int).defaut(J::Num(30.0)).bornes(1.0, 500.0),
            ],
        },
        Outil {
            nom: r##"metrics_container_timeseries"##,
            desc: r##"Resource usage over time for one container, as a short table of timestamped points. Use when the question is about SHAPE rather than level — 'when did it spike', 'has memory been climbing', 'did CPU jump before the restart'. Ask metrics_container_stats first if you don't know which container to look at. Returns about 40 points across the window with both the average and the peak in each bucket, so a real spike survives the downsampling."##,
            destructif: false,
            params: vec![
                Param::new(r##"container_name"##, Ty::Str).desc_in(r##"Container name (exact, prefix or substring) or id prefix."##),
                Param::new(r##"host_name"##, Ty::Str).desc(r##"Host name (as shown by rpc_list_hosts) to disambiguate."##).opt(),
                Param::new(r##"window_hours"##, Ty::Num).defaut(J::Num(6.0)).bornes(0.1, 2160.0),
                Param::new(r##"points"##, Ty::Int).defaut(J::Num(40.0)).bornes(5.0, 200.0),
            ],
        },
        Outil {
            nom: r##"history_get_alerts"##,
            desc: r##"Get stored alerts with summaries — log, container-event and CPU/memory threshold alerts alike. Each row has a Status: 'sent' means a notification actually went out; 'suppressed (held back)' / 'suppressed (rolled into prior incident)' means triage silenced the batch as duplicate noise. Sent rows also show 'follow-up batches absorbed'. Use status='suppressed' for 'which alerts were silenced today'. Optional: after/before (ISO or relative), source (rule name), level, status."##,
            destructif: false,
            params: vec![
                Param::new(r##"after"##, Ty::Str).opt(),
                Param::new(r##"before"##, Ty::Str).opt(),
                Param::new(r##"source"##, Ty::Str).opt(),
                Param::new(r##"level"##, Ty::Str).opt(),
                Param::new(r##"status"##, Ty::Enum(&[r##"sent"##, r##"suppressed"##, r##"muted"##])).opt(),
                Param::new(r##"limit"##, Ty::Int).defaut(J::Num(50.0)).bornes(1.0, 200.0),
            ],
        },
        Outil {
            nom: r##"history_get_findings"##,
            desc: r##"Get the findings of the scheduled log review — problems found by reading the logs, including ones that never raised an alert. Each has a severity, the containers involved, a status (open/ongoing = still happening, resolved = no longer seen), days open, a headline, why it matters and a suggested fix. Use for 'what did the review find', 'is anything still open', 'is the problem with X still happening'. Unresolved first, newest first."##,
            destructif: false,
            params: vec![
                Param::new(r##"status"##, Ty::Enum(&[r##"open"##, r##"ongoing"##, r##"resolved"##, r##"unresolved"##, r##"all"##])).defaut(J::Str(r##"all"##.into())),
                Param::new(r##"include_ignored"##, Ty::Bool).defaut(J::Bool(false)),
                Param::new(r##"limit"##, Ty::Int).defaut(J::Num(50.0)).bornes(1.0, 200.0),
            ],
        },
        Outil {
            nom: r##"ignore_finding"##,
            desc: r##"Ignore one finding from the log review, by the [finding #N] id from history_get_findings: it stays tracked but is no longer reported. ignored=false brings it back. Call it only when the user asks, in their own words, to ignore, dismiss, hide or stop being told about a specific finding, or says yes to your offer to."##,
            destructif: true,
            params: vec![
                Param::new(r##"finding_id"##, Ty::Int),
                Param::new(r##"ignored"##, Ty::Bool).defaut(J::Bool(true)),
            ],
        },
        Outil {
            nom: r##"mute_pattern"##,
            desc: r##"Mute future alerts like a given alert: its log pattern(s), and the same kind of problem on the same container (e.g. every CPU reading of that container, not just the one value). Identify the alert by the [alert #N] id from history_get_alerts. ALWAYS state the exact pattern you are about to mute and get the user's explicit confirmation BEFORE calling this — muting is durable until undone and could hide a real future failure."##,
            destructif: true,
            params: vec![
                Param::new(r##"alert_id"##, Ty::Int),
            ],
        },
        Outil {
            nom: r##"list_mute_rules"##,
            desc: r##"List the currently active mute rules — the patterns whose alerts are being suppressed. Use this to show what's muted before muting or unmuting."##,
            destructif: false,
            params: vec![
            ],
        },
        Outil {
            nom: r##"unmute_pattern"##,
            desc: r##"Undo a mute created from an alert, so alerts matching its pattern(s) resume. Identify the alert by the [alert #N] id from history_get_alerts."##,
            destructif: true,
            params: vec![
                Param::new(r##"alert_id"##, Ty::Int),
            ],
        },
        Outil {
            nom: r##"history_container_changes"##,
            desc: r##"What changed, and how it went: every container image change, config change (compose config hash), exit and OOM kill recorded in the window (default 168 h / 7 days), newest first, with whether the update was made through Dozzle or outside it. With container_name set it returns that container's timeline, oldest first, so you can answer from the order of events: what changed just before the trouble started. Call it with container_name first for 'why did X break?', 'what happened to X?', 'when did X start failing?'."##,
            destructif: false,
            params: vec![
                Param::new(r##"container_name"##, Ty::Str).opt(),
                Param::new(r##"host_name"##, Ty::Str).desc(r##"Host name (as shown by rpc_list_hosts) to disambiguate."##).opt(),
                Param::new(r##"window_hours"##, Ty::Num).defaut(J::Num(168.0)).bornes(1.0, 2160.0),
            ],
        },
        Outil {
            nom: r##"search_logs"##,
            desc: r##"Search container log lines live through Dozzle (no log copy is kept: Dozzle reads Docker's own logs). Full-text/regex query, time window, host, container and level filters are optional. **When the user names a container, pass it via container_name — DO NOT put it in query (query searches log message bodies).** Without container_name, searches running containers (capped by max_containers). Do not bisect time windows to find WHEN something happened — get the timing from history_get_events, then come back once for the logs around it."##,
            destructif: false,
            params: vec![
                Param::new(r##"query"##, Ty::Str).desc(r##"Regex or plain text matched against log messages."##).opt(),
                Param::new(r##"container_name"##, Ty::Str).opt(),
                Param::new(r##"host_name"##, Ty::Str).desc(r##"Host name (as shown by rpc_list_hosts) to disambiguate."##).opt(),
                Param::new(r##"level"##, Ty::Arr(Box::new(Ty::Enum(&[r##"trace"##, r##"debug"##, r##"info"##, r##"warn"##, r##"error"##, r##"fatal"##, r##"unknown"##])))).opt(),
                Param::new(r##"after"##, Ty::Str).desc(r##"ISO or relative (default 1h)."##).opt(),
                Param::new(r##"before"##, Ty::Str).opt(),
                Param::new(r##"limit"##, Ty::Int).defaut(J::Num(100.0)).bornes(1.0, 1000.0),
                Param::new(r##"max_containers"##, Ty::Int).defaut(J::Num(60.0)).bornes(1.0, 400.0),
            ],
        },
        Outil {
            nom: r##"list_dozzle_instances"##,
            desc: r##"List the Dozzle instances this server reports on: instance_id (pass back as instance_id to the notification tools), display name, URL and Dozzle version. Instance-scoped tools apply to the whole Dozzle deployment, not a single Docker host."##,
            destructif: false,
            params: vec![
            ],
        },
        Outil {
            nom: r##"rpc_check_image_updates"##,
            desc: r##"Check which containers run an outdated image: asks each image's registry whether its tag now points to a newer image than the one the container runs. Use for 'what needs updating' or 'is X up to date'. Updating is a separate step: call rpc_update_container only after the user confirms which containers to update."##,
            destructif: false,
            params: vec![
                Param::new(r##"container_name"##, Ty::Str).opt(),
                Param::new(r##"host_name"##, Ty::Str).desc(r##"Host name (as shown by rpc_list_hosts) to disambiguate."##).opt(),
                Param::new(r##"instance_id"##, Ty::Str).desc(r##"instance_id from list_dozzle_instances; defaults to all / the first."##).opt(),
                Param::new(r##"force"##, Ty::Bool).defaut(J::Bool(false)),
            ],
        },
        Outil {
            nom: r##"rpc_create_event_notification"##,
            desc: r##"Create an alert that fires on container lifecycle events (start, stop, die, oom, health_status…). Needs a container_expression selecting which containers to watch and an event expression, e.g. name == "die" && attributes["exitCode"] != "0". Alerts land in dozzle-reporting (history_get_alerts) and its notification channels."##,
            destructif: true,
            params: vec![
                Param::new(r##"name"##, Ty::Str).opt(),
                Param::new(r##"container_expression"##, Ty::Str).desc_in(r##"expr-lang over the container, e.g. name contains "db" or true for all."##),
                Param::new(r##"expression"##, Ty::Str).desc_in(r##"expr-lang over the event: name, attributes["exitCode"], attributes["healthStatus"]."##),
                Param::new(r##"cooldown"##, Ty::Int).desc(r##"Minimum seconds between notifications for the same container."##).opt(),
                Param::new(r##"sample_window"##, Ty::Int).desc(r##"Metric rules: seconds of samples to evaluate (default 15)."##).opt(),
                Param::new(r##"instance_id"##, Ty::Str).desc(r##"instance_id from list_dozzle_instances; defaults to all / the first."##).opt(),
            ],
        },
        Outil {
            nom: r##"rpc_create_log_notification"##,
            desc: r##"Create an alert that fires when a container log line matches a filter. Needs a container_expression and a log expression, e.g. level == "error" or message contains "panic"."##,
            destructif: true,
            params: vec![
                Param::new(r##"name"##, Ty::Str).opt(),
                Param::new(r##"container_expression"##, Ty::Str).desc_in(r##"expr-lang over the container, e.g. name contains "db" or true for all."##),
                Param::new(r##"expression"##, Ty::Str).desc_in(r##"expr-lang over the log line: level, message, stream."##),
                Param::new(r##"cooldown"##, Ty::Int).desc(r##"Minimum seconds between notifications for the same container."##).opt(),
                Param::new(r##"sample_window"##, Ty::Int).desc(r##"Metric rules: seconds of samples to evaluate (default 15)."##).opt(),
                Param::new(r##"instance_id"##, Ty::Str).desc(r##"instance_id from list_dozzle_instances; defaults to all / the first."##).opt(),
            ],
        },
        Outil {
            nom: r##"rpc_create_metric_notification"##,
            desc: r##"Create an alert that fires when container CPU/memory usage crosses a threshold. Needs a container_expression and a metric expression, e.g. cpu >= 90 or memory >= 85."##,
            destructif: true,
            params: vec![
                Param::new(r##"name"##, Ty::Str).opt(),
                Param::new(r##"container_expression"##, Ty::Str).desc_in(r##"expr-lang over the container, e.g. name contains "db" or true for all."##),
                Param::new(r##"expression"##, Ty::Str).desc_in(r##"expr-lang over stats: cpu, memory (percent), mounts[].usedPercent."##),
                Param::new(r##"cooldown"##, Ty::Int).desc(r##"Minimum seconds between notifications for the same container."##).opt(),
                Param::new(r##"sample_window"##, Ty::Int).desc(r##"Metric rules: seconds of samples to evaluate (default 15)."##).opt(),
                Param::new(r##"instance_id"##, Ty::Str).desc(r##"instance_id from list_dozzle_instances; defaults to all / the first."##).opt(),
            ],
        },
        Outil {
            nom: r##"rpc_find_containers"##,
            desc: r##"List or search Docker containers across all hosts. With no filters it returns EVERY container, including stopped and exited ones; filter by name, image, state or health. Returns id, name, image, state, health, host and start time."##,
            destructif: false,
            params: vec![
                Param::new(r##"name"##, Ty::Str).opt(),
                Param::new(r##"image"##, Ty::Str).opt(),
                Param::new(r##"state"##, Ty::Str).opt(),
                Param::new(r##"health"##, Ty::Str).opt(),
                Param::new(r##"host_name"##, Ty::Str).desc(r##"Host name (as shown by rpc_list_hosts) to disambiguate."##).opt(),
                Param::new(r##"limit"##, Ty::Int).defaut(J::Num(200.0)).bornes(1.0, 1000.0),
            ],
        },
        Outil {
            nom: r##"rpc_get_running_container_stats"##,
            desc: r##"Real-time CPU, memory and network usage for all running containers: current values, peaks over the last 5 minutes, and network bytes transferred in the last 5 minutes."##,
            destructif: false,
            params: vec![
                Param::new(r##"host_name"##, Ty::Str).desc(r##"Host name (as shown by rpc_list_hosts) to disambiguate."##).opt(),
                Param::new(r##"limit"##, Ty::Int).defaut(J::Num(50.0)).bornes(1.0, 500.0),
            ],
        },
        Outil {
            nom: r##"rpc_inspect_container"##,
            desc: r##"Detailed configuration of a Docker container: environment variables, port mappings, mounts, restart policy, network mode, labels and resource limits."##,
            destructif: false,
            params: vec![
                Param::new(r##"container_name"##, Ty::Str).desc_in(r##"Container name (exact, prefix or substring) or id prefix."##),
                Param::new(r##"host_name"##, Ty::Str).desc(r##"Host name (as shown by rpc_list_hosts) to disambiguate."##).opt(),
            ],
        },
        Outil {
            nom: r##"rpc_list_hosts"##,
            desc: r##"List all Docker hosts connected to Dozzle with name, CPU cores, total memory, Docker version and availability."##,
            destructif: false,
            params: vec![
            ],
        },
        Outil {
            nom: r##"rpc_list_notifications"##,
            desc: r##"List configured alert rules on a Dozzle instance (with trigger counts and destination). Use this to check whether an alert already exists before creating one."##,
            destructif: false,
            params: vec![
                Param::new(r##"instance_id"##, Ty::Str).desc(r##"instance_id from list_dozzle_instances; defaults to all / the first."##).opt(),
            ],
        },
        Outil {
            nom: r##"rpc_remove_container"##,
            desc: r##"Remove a Docker container. It must be stopped first — call rpc_stop_container if it is still running. Confirm with the user before removing: the container is gone permanently."##,
            destructif: true,
            params: vec![
                Param::new(r##"container_name"##, Ty::Str).desc_in(r##"Container name (exact, prefix or substring) or id prefix."##),
                Param::new(r##"host_name"##, Ty::Str).desc(r##"Host name (as shown by rpc_list_hosts) to disambiguate."##).opt(),
            ],
        },
        Outil {
            nom: r##"rpc_restart_container"##,
            desc: r##"Restart a Docker container."##,
            destructif: true,
            params: vec![
                Param::new(r##"container_name"##, Ty::Str).desc_in(r##"Container name (exact, prefix or substring) or id prefix."##),
                Param::new(r##"host_name"##, Ty::Str).desc(r##"Host name (as shown by rpc_list_hosts) to disambiguate."##).opt(),
            ],
        },
        Outil {
            nom: r##"rpc_rollback_container"##,
            desc: r##"Roll a container back to the image it ran before its last update. NOT AVAILABLE with a self-hosted Dozzle: rollback exists only on Dozzle Cloud's agent channel, not in Dozzle's local HTTP API. Returns the previous image recorded by history so it can be redeployed by hand."##,
            destructif: true,
            params: vec![
                Param::new(r##"container_name"##, Ty::Str).desc_in(r##"Container name (exact, prefix or substring) or id prefix."##),
                Param::new(r##"host_name"##, Ty::Str).desc(r##"Host name (as shown by rpc_list_hosts) to disambiguate."##).opt(),
            ],
        },
        Outil {
            nom: r##"rpc_start_container"##,
            desc: r##"Start a stopped Docker container."##,
            destructif: true,
            params: vec![
                Param::new(r##"container_name"##, Ty::Str).desc_in(r##"Container name (exact, prefix or substring) or id prefix."##),
                Param::new(r##"host_name"##, Ty::Str).desc(r##"Host name (as shown by rpc_list_hosts) to disambiguate."##).opt(),
            ],
        },
        Outil {
            nom: r##"rpc_stop_container"##,
            desc: r##"Stop a running Docker container."##,
            destructif: true,
            params: vec![
                Param::new(r##"container_name"##, Ty::Str).desc_in(r##"Container name (exact, prefix or substring) or id prefix."##),
                Param::new(r##"host_name"##, Ty::Str).desc(r##"Host name (as shown by rpc_list_hosts) to disambiguate."##).opt(),
            ],
        },
        Outil {
            nom: r##"rpc_update_container"##,
            desc: r##"Update a Docker container by pulling the latest version of its image and recreating it with the same configuration. If the image is already up to date, no recreation occurs. A stopped container is never updated: start it first. Confirm with the user first."##,
            destructif: true,
            params: vec![
                Param::new(r##"container_name"##, Ty::Str).desc_in(r##"Container name (exact, prefix or substring) or id prefix."##),
                Param::new(r##"host_name"##, Ty::Str).desc(r##"Host name (as shown by rpc_list_hosts) to disambiguate."##).opt(),
            ],
        },
    ]
}
