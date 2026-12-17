//! Local pressure affects new admissions only. Do not hold a queue lock
//! while sampling, or start a separate monitoring thread for each job.
#[cfg(not(test))]
use std::path::Path;
#[cfg(not(test))]
use sysinfo::{Disks, System};
#[cfg(not(test))]
pub(crate) struct Meter {
    system: System,
    disks: Disks,
    consecutive: u8,
    pub(crate) storage_low: bool,
}
#[cfg(not(test))]
impl Meter {
    pub(crate) fn new() -> Self {
        let mut system = System::new();
        system.refresh_cpu_usage();
        Self {
            system,
            disks: Disks::new_with_refreshed_list(),
            consecutive: 0,
            storage_low: false,
        }
    }
    pub(crate) fn overloaded(&mut self, root: &Path,agent:Option<u32>,wait_ms:u128) -> bool {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        // Only count processes in this agent tree. Large unrelated projects
        // must not consume this project's process allowance.
        let process_pressure=agent.is_some_and(|pid|{
            self.system.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All,sysinfo::ProcessRefreshKind::new());
            let mut children=std::collections::HashMap::<_,Vec<_>>::new();
            for (id,p) in self.system.processes(){
                if let Some(parent)=p.parent(){children.entry(parent).or_default().push(*id);}
            }
            let mut work=vec![sysinfo::Pid::from_u32(pid)];
            let mut seen=std::collections::HashSet::new();
            while let Some(id)=work.pop(){
                if !seen.insert(id){continue}
                if seen.len()>128{return true}
                if let Some(kids)=children.get(&id){work.extend(kids)}
            }
            false
        });
        let low = self
            .disks
            .list_mut()
            .iter_mut()
            .filter(|d| root.starts_with(d.mount_point()))
            .max_by_key(|d| d.mount_point().components().count())
            .is_some_and(|disk| {
                disk.refresh()
                    && disk.total_space() > 0
                    && disk.available_space() < 2 * 1024 * 1024 * 1024
            });
        self.storage_low=low;
        let memory = self.system.total_memory() > 0
            && self.system.available_memory() < self.system.total_memory() / 16;
        sustained(
            &mut self.consecutive,
            low || memory || process_pressure || self.system.global_cpu_usage() > 94. || wait_ms>=250 || file_pressure(agent),
        )
    }
}
fn sustained(count: &mut u8, high: bool) -> bool {
    if !high {
        *count = 0;
        return false;
    }
    *count = count.saturating_add(1);
    *count >= 3
}
#[test]
fn spikes_do_not_throttle_the_pool() {
    let mut n = 0;
    for high in [true, true, false, true, true] {
        assert!(!sustained(&mut n, high))
    }
    assert!(sustained(&mut n, true));
    assert!(!sustained(&mut n, false));
}

#[cfg(not(test))]
fn file_pressure(agent:Option<u32>)->bool {
    #[cfg(unix)]
    {
        let mut limit=libc::rlimit{rlim_cur:0,rlim_max:0};
        // SAFETY: libc initializes a single caller-owned rlimit.
        if unsafe{libc::getrlimit(libc::RLIMIT_NOFILE,&mut limit)}==0 {
            let count=std::fs::read_dir("/dev/fd").map(|r|r.count()).unwrap_or_default();
            if (count as u64+32)>=limit.rlim_cur.saturating_mul(9)/10{return true}
        }
    }
    let Some(pid)=agent else{return false};
    #[cfg(target_os="linux")]
    {
        let root=format!("/proc/{pid}");
        let cap=std::fs::read_to_string(format!("{root}/limits")).ok().and_then(|s|
            s.lines().find_map(|l| l.strip_prefix("Max open files").and_then(|rest|rest.split_whitespace().next()?.parse::<usize>().ok()))).unwrap_or(8192);
        return std::fs::read_dir(format!("{root}/fd")).is_ok_and(|fds|fds.count()+32>=cap.saturating_mul(9)/10)
    }
    #[cfg(target_os="macos")]
    {
        // PROC_PIDLISTFDS returns bytes for proc_fdinfo records. The agent
        // launcher requests 8192 descriptors and never raises the hard limit.
        let mut buf=[0u64;8192];
        let n=unsafe{libc::proc_pidinfo(pid as i32,libc::PROC_PIDLISTFDS,0,buf.as_mut_ptr().cast(),std::mem::size_of_val(&buf) as i32)};
        return n>0 && n as usize/8>=7168
    }
    #[cfg(windows)]
    {
        #[link(name="kernel32")]
        unsafe extern "system" {
            fn OpenProcess(access:u32,inherit:i32,pid:u32)->*mut std::ffi::c_void;
            fn GetProcessHandleCount(h:*mut std::ffi::c_void,n:*mut u32)->i32;
            fn CloseHandle(h:*mut std::ffi::c_void)->i32;
        }
        // SAFETY: request query-only access and release the handle on all paths.
        unsafe {
            let h=OpenProcess(0x1000,0,pid);
            if h.is_null(){return false}
            let mut n=0;
            let ok=GetProcessHandleCount(h,&mut n);
            CloseHandle(h);
            return ok!=0 && n>=16384
        }
    }
    #[cfg(not(any(windows,target_os="linux",target_os="macos")))]
    {let _=pid;false}
}
