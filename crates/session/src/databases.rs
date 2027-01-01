use std::{path::Path, sync::Arc, time::Duration};

use copycraft_core::musicbrainz_id;
use copycraft_net::{Client, Http, RealTimer, Service};
use copycraft_rip::RipReport;
use copycraft_verify::{AccurateRip, Ask, Ctdb, Databases, DiscEvidence, FoundShift};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

const CTDB: Service = Service {
    host: Ctdb::HOST,
    pause: Duration::from_secs(1),
    max_bytes: Ctdb::MAX_BYTES,
    keep: DAY,
    leads_to: &[],
};

/// Parity data of an entry never change.
const PARITY: Service = Service {
    host: Ctdb::PARITY_HOST,
    pause: Duration::from_secs(1),
    max_bytes: Ctdb::MAX_PARITY_BYTES,
    keep: Duration::from_secs(30 * 24 * 60 * 60),
    leads_to: &[],
};

const ACCURATERIP: Service = Service {
    host: AccurateRip::HOST,
    pause: Duration::from_secs(1),
    max_bytes: AccurateRip::MAX_BYTES,
    keep: DAY,
    leads_to: &[],
};

/// Which databases may be asked. None unless somebody says so.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Checks {
    pub ctdb: bool,
    /// Stays off until the operator of the service agrees (docs/spec.md, R-V2).
    pub accuraterip: bool,
}

/// A verifier for the engine. A database that is off is not even built, so nothing can ask it.
pub fn databases(client: &Arc<Client>, checks: Checks) -> Databases {
    let ask = |services: &'static [Service]| -> Ask {
        let client = client.clone();
        // Without an answer the rip goes on as if the disc were unknown.
        Arc::new(move |url, time| {
            let host = url.split('/').nth(2)?;
            let service = services.iter().find(|service| service.host == host)?;
            client.get(service, url, time).ok().flatten()
        })
    };
    Databases {
        ctdb: checks.ctdb.then(|| Ctdb::new(ask(&[CTDB, PARITY]))),
        accuraterip: checks
            .accuraterip
            .then(|| AccurateRip::new(ask(&[ACCURATERIP]))),
    }
}

/// The databases that may be asked over the real network: CTDB, and AccurateRip not before its
/// operator agrees. Answers are kept beside the library. Never use it for simulated discs.
///
/// Without a connection nothing is asked, and the rip goes on as if the disc were unknown.
pub fn online(library: Option<&Path>) -> Databases {
    let Ok(http) = Http::new() else {
        return Databases::default();
    };
    let cache = library.and_then(Path::parent).map(|f| f.join("answers"));
    let client = Client::new(Box::new(http), Box::new(RealTimer::default()), cache);
    let checks = Checks {
        ctdb: true,
        accuraterip: false,
    };
    databases(&Arc::new(client), checks)
}

/// What a finished rip says about the read offset of the drive. Collect it from several discs for
/// [`copycraft_verify::judge_offset`].
pub fn offset_evidence(report: &RipReport, shifts: &[FoundShift]) -> Option<DiscEvidence> {
    let used = report.profile.offset.unwrap_or(0);
    let supported = shifts.iter().filter(|shift| shift.count >= 2);
    let offsets: Vec<i32> = supported.map(|shift| used + shift.samples).collect();
    let disc = musicbrainz_id(report.toc.as_ref()?)?;
    (!offsets.is_empty()).then_some(DiscEvidence { disc, offsets })
}
