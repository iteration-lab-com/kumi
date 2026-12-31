//! How many CPUs this process may use: those the system lets it run on, and no more than the
//! quota of the container it is in.
//!
//! `std::thread::available_parallelism` answers the same, and is what every other system than
//! Linux is asked with. On Linux it is 13 KB of every program, for one number read once at
//! start, so there the same files are read here.

/// The CPUs this process may use, at least one.
#[cfg(not(target_os = "linux"))]
pub fn usable() -> usize {
    std::thread::available_parallelism().map_or(4, |n| n.get())
}

/// The CPUs this process may use, at least one. Four on a Linux that has no `/proc` to say.
#[cfg(target_os = "linux")]
pub fn usable() -> usize {
    let mut buf = vec![0; 16 << 10];
    let allowed = read("/proc/thread-self/status", &mut buf).and_then(allowed).unwrap_or(4);
    let quota = read("/proc/self/cgroup", &mut buf).map_or(usize::MAX, |groups| quota(groups, |path, line| line(read(path, &mut [0; 64])?)));
    allowed.min(quota).max(1)
}

/// The whole lines at the start of a file of the kernel's: one read gives all that fits.
#[cfg(target_os = "linux")]
fn read<'a>(path: &str, buf: &'a mut [u8]) -> Option<&'a str> {
    let n = std::io::Read::read(&mut std::fs::File::open(path).ok()?, buf).ok()?;
    let end = buf[..n].iter().rposition(|b| *b == b'\n')?;
    std::str::from_utf8(&buf[..end]).ok()
}

/// How many CPUs `Cpus_allowed` of a thread's `status` names: a mask in hexadecimal, in groups
/// of 32 with commas between them.
#[cfg(any(target_os = "linux", test))]
fn allowed(status: &str) -> Option<usize> {
    let mask = status.lines().find_map(|l| l.strip_prefix("Cpus_allowed:"))?.trim();
    let mut n = 0;
    for digit in mask.chars().filter(|c| *c != ',') {
        n += digit.to_digit(16)?.count_ones() as usize;
    }
    (n > 0).then_some(n)
}

/// The number in a file, or in its place what `line` makes of the file's text.
#[cfg(any(target_os = "linux", test))]
type Ask<'a> = &'a dyn Fn(&str) -> Option<usize>;

/// The whole CPUs that the control groups in `groups` (`/proc/self/cgroup`) leave a process:
/// the least that its own group or any above it allows. `ask` reads a file.
#[cfg(any(target_os = "linux", test))]
fn quota(groups: &str, ask: impl Fn(&str, Ask) -> Option<usize>) -> usize {
    let number = |path: &str| ask(path, &|text| text.trim().parse().ok());
    let mut least = usize::MAX;
    // `0::/path` is version 2; `4:cpu,cpuacct:/path` the controller of version 1.
    for line in groups.lines() {
        let mut parts = line.splitn(3, ':').skip(1);
        let (Some(controllers), Some(path)) = (parts.next(), parts.next()) else { continue };
        let mounts: &[&str] = match controllers {
            "" => &["/sys/fs/cgroup"],
            c if c.split(',').any(|c| c == "cpu") => &["/sys/fs/cgroup/cpu", "/sys/fs/cgroup/cpu,cpuacct"],
            _ => continue,
        };
        for mount in mounts {
            let mut at = path.trim_end_matches('/');
            loop {
                let allowed = if controllers.is_empty() {
                    ask(&format!("{mount}{at}/cpu.max"), &|text| {
                        let (most, period) = text.trim().split_once(' ')?;
                        most.parse::<usize>().ok()?.checked_div(period.parse().ok()?)
                    })
                } else {
                    // No quota is -1 there, which is no number here.
                    number(&format!("{mount}{at}/cpu.cfs_quota_us")).and_then(|most| most.checked_div(number(&format!("{mount}{at}/cpu.cfs_period_us"))?))
                };
                least = least.min(allowed.unwrap_or(usize::MAX));
                match at.rfind('/') {
                    Some(up) => at = &at[..up],
                    None => break,
                }
            }
        }
    }
    least
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mask_is_counted() {
        for (status, n) in [
            ("Name:\tx\nCpus_allowed:\tfff\nCpus_allowed_list:\t0-11\n", Some(12)),
            ("Cpus_allowed:\tffffffff,ffffffff\n", Some(64)),
            ("Cpus_allowed:\t00000000,00000410\n", Some(2)),
            ("Cpus_allowed:\t0\n", None),
            ("Cpus_allowed:\tnonsense\n", None),
            ("Cpus_allowed_list:\t0-11\n", None),
            ("", None),
        ] {
            assert_eq!(allowed(status), n, "{status:?}");
        }
    }

    /// `quota` over files that are given here.
    fn of(groups: &str, files: &[(&str, &str)]) -> usize {
        quota(groups, |path, line| line(files.iter().find(|(p, _)| *p == path)?.1))
    }

    #[test]
    fn the_smallest_quota_on_the_way_up_counts() {
        const NONE: usize = usize::MAX;
        let v2 = "0::/a/b\n";
        assert_eq!(of(v2, &[]), NONE);
        assert_eq!(of(v2, &[("/sys/fs/cgroup/a/b/cpu.max", "max 100000\n"), ("/sys/fs/cgroup/a/cpu.max", "max 100000\n")]), NONE);
        assert_eq!(of(v2, &[("/sys/fs/cgroup/a/b/cpu.max", "400000 100000\n"), ("/sys/fs/cgroup/a/cpu.max", "250000 100000\n")]), 2);
        assert_eq!(of(v2, &[("/sys/fs/cgroup/a/b/cpu.max", "50000 100000\n")]), 0);
        assert_eq!(of(v2, &[("/sys/fs/cgroup/a/b/cpu.max", "50000 0\n")]), NONE);
        // In a container of its own the group is the root of what is mounted.
        assert_eq!(of("0::/\n", &[("/sys/fs/cgroup/cpu.max", "300000 100000\n")]), 3);
        let v1 = "12:memory:/x\n4:cpu,cpuacct:/docker/1\n0::/\n";
        let files = |quota| [("/sys/fs/cgroup/cpu/cpu.cfs_quota_us", quota), ("/sys/fs/cgroup/cpu/cpu.cfs_period_us", "100000\n")];
        assert_eq!(of(v1, &files("200000\n")), 2);
        assert_eq!(of(v1, &files("-1\n")), NONE);
        assert_eq!(of("not a line\n:\n0::\n", &[]), NONE);
    }

    #[test]
    fn it_agrees_with_the_standard_library() {
        assert_eq!(usable(), std::thread::available_parallelism().unwrap().get());
    }
}
