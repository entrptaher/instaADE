//! What a workspace used this month, for the Usage screen: its cost, its limits, and the cost
//! of each sandbox. Read when the user opens the screen or clicks Refresh, never on a timer.
//! It only reads: no sandbox wakes for it.

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::api::{MachineUsage, MachineUsageList, OrgCost, Usage};

/// The most sandboxes one read lists: those that used the most compute this month.
pub const LISTED: usize = 100;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageView {
    /// The workspace it is of.
    pub org_id: String,
    /// This month's cost. None when the server does not say it.
    pub cost: Option<CostView>,
    pub sandboxes: CountView,
    pub snapshots: CountView,
    /// The `/data` disks of every sandbox, in GiB.
    pub disk: CountView,
    /// The cost of each sandbox, the highest first. None when the server did not list them.
    pub by_sandbox: Option<Vec<SandboxCost>>,
    /// Sandboxes of this month that `by_sandbox` leaves out.
    pub more: i64,
}

/// USD, as instabox's hourly rating priced it up to `rated_until`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CostView {
    pub month_start: DateTime<Utc>,
    pub rated_until: Option<DateTime<Utc>>,
    pub total: f64,
    /// What the plan includes this month.
    pub included: f64,
    /// Beyond that.
    pub over: f64,
    pub compute: f64,
    pub gpu: f64,
    pub mac: f64,
    pub disk: f64,
    pub traffic: f64,
    /// What `total` holds beyond the parts above, such as extra starts.
    pub other: f64,
    pub credits: f64,
    pub credits_expire: Option<DateTime<Utc>>,
    /// The hours the free sandboxes ran this month. They cost nothing.
    pub free_hours: f64,
}

/// What is in use, and the most the plan allows. None: no limit.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CountView {
    pub used: Option<f64>,
    pub max: Option<f64>,
}

/// One sandbox's cost this month at list prices, before what the plan includes.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxCost {
    pub id: String,
    pub name: Option<String>,
    pub usd: f64,
    pub running_seconds: i64,
    pub deleted: bool,
}

fn cost(c: &OrgCost) -> CostView {
    let parts = c.runtime_usd + c.gpu_usd + c.macos_usd + c.storage_usd + c.egress_usd;
    CostView {
        month_start: c.period_start,
        rated_until: c.rated_until,
        total: c.cost_usd,
        included: c.allowance_usd,
        over: c.overage_usd,
        compute: c.runtime_usd,
        gpu: c.gpu_usd,
        mac: c.macos_usd,
        disk: c.storage_usd,
        traffic: c.egress_usd,
        other: (c.cost_usd - parts).max(0.0),
        credits: c.credits_usd,
        credits_expire: c.credits_expire_at,
        free_hours: c.free_sandbox_hours,
    }
}

fn sandbox(m: &MachineUsage) -> SandboxCost {
    SandboxCost {
        id: m.id.clone(),
        name: m.name.clone(),
        usd: m.compute_usd + m.gpu_usd + m.disk_usd + m.egress_usd,
        running_seconds: m.running_seconds,
        deleted: m.deleted_at.is_some(),
    }
}

/// The screen's numbers of workspace `org`. `list` is None when that read failed: the cost and
/// the limits show without it.
pub fn view(org: &str, u: &Usage, list: Option<&MachineUsageList>) -> UsageView {
    let l = &u.limits;
    // A 0 is "no limit" only when the server lists it as one.
    let count = |used: Option<f64>, max: Option<f64>, name: &str| CountView {
        used,
        max: max.filter(|_| !l.unlimited.iter().flatten().any(|n| n == name)),
    };
    let disk = u
        .allocated_disk_gib
        .or_else(|| u.cost.as_ref().and_then(|c| c.allocated_disk_gib));
    let by_sandbox = list.map(|l| {
        let mut rows: Vec<SandboxCost> = l.machines.iter().map(sandbox).collect();
        rows.sort_by(|a, b| {
            b.usd
                .total_cmp(&a.usd)
                .then(b.running_seconds.cmp(&a.running_seconds))
        });
        rows
    });
    UsageView {
        org_id: org.to_string(),
        cost: u.cost.as_ref().map(cost),
        sandboxes: count(
            u.machines.map(|n| n as f64),
            l.max_machines.map(|n| n as f64),
            "maxMachines",
        ),
        snapshots: count(
            u.snapshots.map(|n| n as f64),
            l.max_snapshots.map(|n| n as f64),
            "maxSnapshots",
        ),
        disk: count(disk, l.max_stored_gib, "maxStoredGiB"),
        more: list.map_or(0, |l| (l.total - l.machines.len() as i64).max(0)),
        by_sandbox,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn usage(v: serde_json::Value) -> Usage {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn the_parts_add_up_to_the_cost_of_the_month() {
        let u = usage(json!({
            "machines": 3, "snapshots": 2, "allocatedDiskGiB": 120,
            "limits": {"maxMachines": 0, "maxSnapshots": 50, "maxStoredGiB": 1024, "unlimited": ["maxMachines"]},
            "cost": {"periodStart": "2026-12-01T00:00:00Z", "ratedUntil": "2026-12-24T09:00:00Z",
                "costUSD": 12.5, "allowanceUSD": 20, "overageUSD": 0, "runtimeUSD": 7, "gpuUSD": 3,
                "storageUSD": 1, "egressUSD": 0.5, "extraStartsUSD": 1, "creditsUSD": 4,
                "allocatedDiskGiB": 1, "freeSandboxHours": 0}
        }));
        let v = view("o1", &u, None);
        let c = v.cost.unwrap();
        assert_eq!((c.total, c.included, c.other), (12.5, 20.0, 1.0));
        assert_eq!(
            c.compute + c.gpu + c.mac + c.disk + c.traffic + c.other,
            c.total
        );
        // The live count wins over the hourly one.
        assert_eq!((v.disk.used, v.disk.max), (Some(120.0), Some(1024.0)));
        assert_eq!((v.sandboxes.used, v.sandboxes.max), (Some(3.0), None));
        assert_eq!((v.snapshots.used, v.snapshots.max), (Some(2.0), Some(50.0)));
        assert_eq!((v.by_sandbox, v.more), (None, 0));
    }

    #[test]
    fn a_cost_that_does_not_read_leaves_the_limits() {
        for cost in [json!(null), json!({"costUSD": 1}), json!("none"), json!([])] {
            let u = usage(json!({"limits": {"maxMachines": 3}, "cost": cost}));
            assert_eq!((u.cost, u.limits.max_machines), (None, Some(3)));
        }
    }

    #[test]
    fn a_zero_that_is_not_listed_as_unlimited_is_a_limit() {
        let v = view("o1", &usage(json!({"limits": {"maxMachines": 0}})), None);
        assert_eq!(v.sandboxes.max, Some(0.0));
        assert_eq!(
            (v.disk.used, v.sandboxes.used, v.snapshots.used),
            (None, None, None)
        );
        // An older server says neither the cost nor the other limits.
        assert_eq!((v.cost, v.snapshots.max, v.disk.max), (None, None, None));
    }

    #[test]
    fn sandboxes_come_by_their_whole_cost() {
        let list: MachineUsageList = serde_json::from_value(json!({"total": 5, "machines": [
            {"id": "a", "name": "cpu", "computeUSD": 2, "diskUSD": 0.1, "egressUSD": 0, "runningSeconds": 3600},
            {"id": "b", "name": "gpu", "computeUSD": 1, "gpuUSD": 9, "diskUSD": 0, "egressUSD": 0, "runningSeconds": 60},
            {"id": "c", "name": null, "computeUSD": 0, "diskUSD": 0, "egressUSD": 0, "runningSeconds": 5,
             "deletedAt": "2026-12-02T00:00:00Z"}
        ]})).unwrap();
        let v = view("o1", &Usage::default(), Some(&list));
        let rows = v.by_sandbox.unwrap();
        assert_eq!(
            rows.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            ["b", "a", "c"]
        );
        assert_eq!((rows[0].usd, rows[2].deleted, v.more), (10.0, true, 2));
    }
}
