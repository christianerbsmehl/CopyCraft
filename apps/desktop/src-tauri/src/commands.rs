use std::{
    path::PathBuf,
    sync::{Mutex, MutexGuard, OnceLock, PoisonError},
};

use copycraft_core::Toc;
use copycraft_encode::Cover;
use copycraft_rip::CancelToken;
use copycraft_session::{Names, OwnCover};
use tauri::{
    async_runtime::spawn_blocking,
    ipc::{Channel, InvokeBody, Request},
    AppHandle, Manager, State,
};

use crate::{
    computer::Computer,
    spots::Spots,
    view::{
        AlbumView, CoverChoice, CoverView, DiscView, DriveView, FormatChoice, NamesView,
        NamingView, PictureView, PlanView, Problem, ProblemCode, RipNews, RipRequest, RipResult,
        SettingsView, Source, SpotView, UnfinishedView,
    },
    work,
};

/// One job at a time: a second one would disturb the drive.
pub struct Jobs {
    simulation: Option<PathBuf>,
    /// Set up with the first question.
    names: OnceLock<Option<Names>>,
    now: Mutex<Now>,
}

#[derive(Default)]
struct Now {
    job: Option<CancelToken>,
    /// The job has files to put in order before the program may end.
    tidy: bool,
    /// The window goes as soon as the job is done.
    closing: bool,
    /// The disc the window shows.
    disc: Option<Toc>,
    /// The places of the last rip.
    spots: Option<Spots>,
    /// The pictures shown for the disc. Their places are their IDs.
    covers: Vec<Cover>,
}

impl Jobs {
    pub fn new(simulation: Option<PathBuf>) -> Self {
        Self {
            simulation,
            names: OnceLock::new(),
            now: Mutex::default(),
        }
    }

    fn now(&self) -> MutexGuard<'_, Now> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `None`: nobody may be asked. `allowed` is what the owner says.
    fn names(&self, allowed: bool) -> Option<&Names> {
        if !allowed {
            return None;
        }
        let online = || Names::online(copycraft_library::default_path().as_deref());
        self.names.get_or_init(online).as_ref()
    }

    fn show(&self, cover: Cover) -> PictureView {
        let id = {
            let covers = &mut self.now().covers;
            let known = covers.iter().position(|other| *other == cover);
            known.unwrap_or_else(|| {
                covers.push(cover.clone());
                covers.len() - 1
            })
        };
        PictureView::new(id as u32, &cover)
    }

    fn cover(&self, id: u32) -> Result<Cover, Problem> {
        let cover = self.now().covers.get(id as usize).cloned();
        cover.ok_or_else(|| Problem::new(ProblemCode::Internal, "no such picture"))
    }

    fn begin(&self, tidy: bool) -> Result<CancelToken, Problem> {
        let mut now = self.now();
        if now.job.is_some() {
            return Err(Problem::new(ProblemCode::Busy, "another job is running"));
        }
        let cancel = CancelToken::default();
        now.job = Some(cancel.clone());
        now.tidy = tidy;
        Ok(cancel)
    }

    fn cancel(&self) {
        if let Some(job) = &self.now().job {
            job.cancel();
        }
    }

    fn finish(&self) {
        if let Some(job) = &self.now().job {
            job.finish();
        }
    }

    /// Whether the window has to wait for a job, which is cancelled. Questions to a drive have
    /// nothing to lose, and Windows can block a drive for minutes.
    pub fn close(&self) -> bool {
        self.cancel();
        let mut now = self.now();
        now.closing = now.job.is_some() && now.tidy;
        now.closing
    }
}

/// Runs a job away from the window and lets nobody else in meanwhile. The window waits for a
/// `tidy` one before it closes.
async fn run<T: Send + 'static>(
    app: AppHandle,
    tidy: bool,
    job: impl FnOnce(&CancelToken) -> Result<T, Problem> + Send + 'static,
) -> Result<T, Problem> {
    let cancel = app.state::<Jobs>().begin(tidy)?;
    let done = spawn_blocking(move || job(&cancel)).await;
    let closing = {
        let jobs = app.state::<Jobs>();
        let mut now = jobs.now();
        now.job = None;
        now.closing
    };
    if closing {
        app.exit(0);
    }
    done.unwrap_or_else(|error| Err(Problem::new(ProblemCode::Internal, error)))
}

/// The simulated drive named at the start.
#[tauri::command]
pub fn start_source(jobs: State<'_, Jobs>) -> Option<Source> {
    let path = jobs.simulation.clone()?;
    Some(Source::Simulated { path })
}

#[tauri::command]
pub async fn drives(app: AppHandle) -> Result<Vec<DriveView>, Problem> {
    run(app, false, |_| Ok(work::drives(&Computer))).await
}

#[tauri::command]
pub async fn disc(app: AppHandle, source: Source) -> Result<DiscView, Problem> {
    let jobs = app.clone();
    run(app, false, move |_| {
        {
            let jobs = jobs.state::<Jobs>();
            let mut now = jobs.now();
            (now.disc, now.spots) = (None, None);
            now.covers.clear();
        }
        let (toc, view) = work::disc(&source, &Computer)?;
        jobs.state::<Jobs>().now().disc = Some(toc);
        Ok(view)
    })
    .await
}

/// Whether an interrupted rip is waiting in the folder. Leaves the drive alone.
#[tauri::command(async)]
pub fn unfinished(jobs: State<'_, Jobs>, folder: PathBuf) -> Option<UnfinishedView> {
    let disc = jobs.now().disc.clone();
    work::unfinished(&folder, disc.as_ref())
}

/// Who made the disc in the window and what its tracks are called. Leaves the drive alone.
#[tauri::command(async)]
pub fn names(jobs: State<'_, Jobs>, source: Source, online: bool) -> NamesView {
    let disc = jobs.now().disc.clone();
    disc.map_or(NamesView::Off, |disc| {
        work::names(&source, &disc, || jobs.names(online))
    })
}

/// The album of the disc in the window as the owner left it.
#[tauri::command(async)]
pub fn album(jobs: State<'_, Jobs>, source: Source) -> Option<AlbumView> {
    let disc = jobs.now().disc.clone()?;
    work::album(&source, &disc, &copycraft_library::default_path()?)
}

/// Returns why it could not be kept.
#[tauri::command(async)]
pub fn keep_album(jobs: State<'_, Jobs>, source: Source, album: AlbumView) -> Option<String> {
    let disc = jobs.now().disc.clone()?;
    work::keep_album(&source, &disc, &copycraft_library::default_path()?, album)
}

/// The front of the disc in the window: the owner's picture, otherwise that of the edition.
#[tauri::command(async)]
pub fn cover(
    jobs: State<'_, Jobs>,
    source: Source,
    release: Option<String>,
    online: bool,
) -> CoverView {
    let Some(disc) = jobs.now().disc.clone() else {
        return CoverView::default();
    };
    let library = copycraft_library::default_path().unwrap_or_default();
    if let Some(own) = work::own_cover(&source, &disc, &library) {
        return CoverView {
            own: true,
            picture: own.picture().map(|cover| jobs.show(cover)),
            problem: None,
        };
    }
    match work::front(&source, release.as_deref(), || jobs.names(online)) {
        Ok(found) => CoverView {
            picture: found.map(|cover| jobs.show(cover)),
            ..CoverView::default()
        },
        Err(problem) => CoverView {
            problem: Some(problem),
            ..CoverView::default()
        },
    }
}

/// Takes the bytes of a file that the owner chose or dropped.
#[tauri::command(async)]
pub fn take_cover(jobs: State<'_, Jobs>, request: Request<'_>) -> Result<PictureView, Problem> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err(Problem::new(ProblemCode::Internal, "no bytes"));
    };
    Ok(jobs.show(Cover::new(bytes.clone())?))
}

/// Returns why it could not be kept.
#[tauri::command(async)]
pub fn keep_cover(
    jobs: State<'_, Jobs>,
    source: Source,
    choice: CoverChoice,
) -> Result<Option<String>, Problem> {
    let own = match choice {
        CoverChoice::Picture { id } => Some(OwnCover::Picture(jobs.cover(id)?)),
        CoverChoice::Nothing => Some(OwnCover::Nothing),
        CoverChoice::Found => None,
    };
    let disc = jobs.now().disc.clone();
    let Some((disc, library)) = disc.zip(copycraft_library::default_path()) else {
        return Ok(None);
    };
    Ok(work::keep_cover(&source, &disc, &library, own.as_ref()))
}

/// Without a library the settings are the usual ones.
#[tauri::command(async)]
pub fn settings() -> SettingsView {
    work::settings(&copycraft_library::default_path().unwrap_or_default())
}

/// Returns why they could not be kept.
#[tauri::command(async)]
pub fn keep_settings(folder: Option<PathBuf>, naming: Option<NamingView>) -> Option<String> {
    work::keep_settings(&copycraft_library::default_path()?, folder, naming)
}

/// What the files of the disc in the window would be called. Leaves the drive alone.
#[tauri::command(async)]
pub fn plan(
    jobs: State<'_, Jobs>,
    folder: PathBuf,
    album: AlbumView,
    naming: NamingView,
    format: FormatChoice,
) -> Option<PlanView> {
    let disc = jobs.now().disc.clone()?;
    Some(work::plan(&folder, &disc, album, naming, format))
}

#[tauri::command]
pub async fn rip(
    app: AppHandle,
    request: RipRequest,
    news: Channel<RipNews>,
) -> Result<RipResult, Problem> {
    let jobs = app.clone();
    run(app, true, move |cancel| {
        jobs.state::<Jobs>().now().spots = None;
        let library = copycraft_library::default_path();
        // A window that is gone needs no news.
        let tell = |item| drop(news.send(item));
        let cover = request.cover.map(|id| jobs.state::<Jobs>().cover(id));
        let cover = cover.transpose()?;
        let library = library.as_deref();
        let (result, spots) = work::rip(&request, cover, &Computer, library, cancel, &tell)?;
        jobs.state::<Jobs>().now().spots = Some(spots);
        Ok(result)
    })
    .await
}

/// What the last rip knows about a place on the disc, or about trouble at most `within` sectors
/// away from it.
#[tauri::command]
pub fn spot(jobs: State<'_, Jobs>, sector: i32, within: u32) -> Option<SpotView> {
    jobs.now().spots.as_ref()?.near(sector, within)
}

#[tauri::command]
pub fn cancel(jobs: State<'_, Jobs>) {
    jobs.cancel();
}

/// No more rereading: save what there is.
#[tauri::command]
pub fn finish(jobs: State<'_, Jobs>) {
    jobs.finish();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whoever_says_no_is_not_even_connected() {
        let jobs = Jobs::new(None);
        assert!(jobs.names(false).is_none());
        assert!(jobs.names.get().is_none());
    }

    #[test]
    fn only_a_rip_keeps_the_window_open() {
        for tidy in [false, true] {
            let jobs = Jobs::new(None);
            assert!(!jobs.close());
            let cancel = jobs.begin(tidy).unwrap();
            assert_eq!(jobs.close(), tidy);
            assert!(cancel.is_cancelled());
        }
    }
}
