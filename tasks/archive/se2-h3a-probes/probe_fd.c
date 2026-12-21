// SE2-H3a native Linux descriptor-inheritance probes (research artifact).
//
// Bounded, self-terminating experiments for the H3a feasibility report.
// No production code is touched. Build and run via run.sh.
//
// Modes:
//   report          list this process's fds (probe helper, exec target)
//   fwd-base        sentinel non-CLOEXEC fds, child execs WITHOUT closure
//   fwd-close       same, child applies close_range preserving handshake
//   fwd-high        high fd + above-lowered-soft-limit fd: loop vs close_range
//   rev-race        pipe()+delay+fcntl (macOS pattern) vs pipe2(O_CLOEXEC)
//   eof             captured write end delays EOF; CLOEXEC control does not

#define _GNU_SOURCE
#include <dirent.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/resource.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/types.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

static int list_fds(int *out, int max) {
    DIR *d = opendir("/proc/self/fd");
    if (!d) return -1;
    int n = 0;
    struct dirent *e;
    int dfd = dirfd(d);
    while ((e = readdir(d)) != NULL) {
        if (e->d_name[0] == '.') continue;
        int fd = atoi(e->d_name);
        if (fd == dfd) continue;
        if (n < max) out[n++] = fd;
    }
    closedir(d);
    // insertion sort, tiny n
    for (int i = 1; i < n; i++) {
        int v = out[i], j = i - 1;
        while (j >= 0 && out[j] > v) { out[j + 1] = out[j]; j--; }
        out[j + 1] = v;
    }
    return n;
}

static int cmp_env_fd(const char *name) {
    const char *v = getenv(name);
    return v ? atoi(v) : -1;
}

// report: print own fd inventory; exit 0. If PROBE_CHECK_FD names an fd,
// also print whether it is open and its type.
static int mode_report(void) {
    int fds[4096];
    int n = list_fds(fds, 4096);
    printf("fds:");
    for (int i = 0; i < n; i++) printf(" %d", fds[i]);
    printf("\n");
    int chk = cmp_env_fd("PROBE_CHECK_FD");
    if (chk >= 0) {
        struct stat st;
        if (fstat(chk, &st) == 0)
            printf("check fd %d: OPEN type=%s\n", chk,
                   S_ISFIFO(st.st_mode) ? "fifo" :
                   S_ISREG(st.st_mode) ? "file" :
                   S_ISSOCK(st.st_mode) ? "socket" : "other");
        else
            printf("check fd %d: closed\n", chk);
    }
    fflush(stdout);
    return 0;
}

// Shared setup for fwd-*: open a sentinel regular file WITHOUT CLOEXEC and
// a socketpair end WITHOUT CLOEXEC in the parent, plus an executor-style
// handshake pipe (CLOEXEC) and an output pipe (CLOEXEC). Fork; the child
// mimics the accepted exec_child ordering (dup2 output->1, keep the
// handshake writer until exec) and optionally closes unrelated fds.
// Returns via parent's observations printed to the real stdout.
struct fwd_result {
    int sentinel_file_fd, sentinel_sock_fd, hs_write_fd;
};

static void child_exec_report(int out_write, int hs_write, int do_close) {
    // mimic exec_child: close the parent's read ends is the parent's job;
    // here: dup2 output pipe to stdout, keep hs_write, exec the reporter.
    if (dup2(out_write, STDOUT_FILENO) < 0) _exit(90);
    if (out_write > 2) close(out_write);
    if (do_close) {
        // two ranges preserving hs_write (the plan's descriptor contract)
        syscall(SYS_close_range, 3u, (unsigned)(hs_write - 1), 0u);
        syscall(SYS_close_range, (unsigned)(hs_write + 1), ~0u, 0u);
    }
    // prove the handshake is still usable after closure
    char b = 'H';
    if (write(hs_write, &b, 1) != 1) _exit(91);
    char self[256];
    snprintf(self, sizeof self, "/proc/self/exe");
    char chk[32];
    // sentinel fds were recorded in env by the parent before fork
    execl(self, "probe_fd", "report", (char *)NULL);
    (void)chk;
    _exit(92);
}

static int run_fwd(int do_close) {
    char tmpl[] = "/tmp/h3a-sentinel-XXXXXX";
    int sfile = mkstemp(tmpl);               // no O_CLOEXEC: deliberate
    unlink(tmpl);
    int sv[2];
    if (socketpair(AF_UNIX, SOCK_STREAM, 0, sv) != 0) { perror("socketpair"); return 1; }
    // socketpair fds have no CLOEXEC here: deliberate sentinel
    int hs[2], out[2];
    if (pipe2(hs, O_CLOEXEC) != 0 || pipe2(out, O_CLOEXEC) != 0) { perror("pipe2"); return 1; }
    char envbuf[64];
    snprintf(envbuf, sizeof envbuf, "PROBE_CHECK_FD=%d", sfile);
    putenv(envbuf);
    printf("parent: sentinel_file=%d sentinel_sock=%d hs_write=%d\n",
           sfile, sv[0], hs[1]);
    pid_t pid = fork();
    if (pid == 0) {
        close(hs[0]); close(out[0]);
        close(sv[1]);
        child_exec_report(out[1], hs[1], do_close);
    }
    close(hs[1]); close(out[1]);
    char b;
    ssize_t hn = read(hs[0], &b, 1);
    printf("parent: handshake byte read: %s\n", hn == 1 ? "yes ('H')" : "NO");
    // drain child stdout
    char buf[1024]; ssize_t r;
    printf("child report: ");
    fflush(stdout);
    while ((r = read(out[0], buf, sizeof buf)) > 0) fwrite(buf, 1, (size_t)r, stdout);
    int status; waitpid(pid, &status, 0);
    // after exec, hs_write (CLOEXEC) must be closed: EOF expected
    hn = read(hs[0], &b, 1);
    printf("parent: handshake EOF after exec: %s\n", hn == 0 ? "yes" : "NO");
    close(sfile); close(sv[0]); close(sv[1]); close(hs[0]); close(out[0]);
    return 0;
}

// fwd-high: (a) sentinel moved to fd 4000; (b) sentinel at fd 200 with the
// soft RLIMIT_NOFILE lowered to 64 afterwards. Compare a close loop bounded
// by the soft limit against close_range.
static int high_case(int use_close_range) {
    struct rlimit rl;
    getrlimit(RLIMIT_NOFILE, &rl);
    rl.rlim_cur = 65536;
    setrlimit(RLIMIT_NOFILE, &rl);
    int lo = open("/dev/null", O_RDONLY);            // will be moved to 200
    int hi = open("/dev/null", O_RDONLY);            // will be moved to 4000
    dup2(lo, 200); dup2(hi, 4000);
    close(lo); close(hi);
    // lower the soft limit below both open fds
    rl.rlim_cur = 64;
    setrlimit(RLIMIT_NOFILE, &rl);
    pid_t pid = fork();
    if (pid == 0) {
        if (use_close_range) {
            syscall(SYS_close_range, 3u, ~0u, 0u);
        } else {
            struct rlimit cur; getrlimit(RLIMIT_NOFILE, &cur);
            for (unsigned fd = 3; fd < cur.rlim_cur; fd++) close((int)fd);
        }
        int fds[8192]; int n = list_fds(fds, 8192);
        printf("fds:");
        for (int i = 0; i < n; i++) printf(" %d", fds[i]);
        printf("\n");
        fflush(stdout);
        _exit(0);
    }
    int status; waitpid(pid, &status, 0);
    return 0;
}

static int mode_high(void) {
    printf("loop bounded by soft limit (64), fds open at 200 and 4000: ");
    fflush(stdout);
    high_case(0);
    printf("close_range(3, ~0U), same setup: ");
    fflush(stdout);
    high_case(1);
    return 0;
}

// rev-race: creator thread makes pipes in one of two patterns; spawner
// thread forks stranger children that check whether the creator's current
// pipe read end (fd number published via atomic) is open in the child.
static atomic_int g_pipe_read_fd;
static atomic_int g_captures;
static atomic_int g_spawns;
static atomic_int g_stop;

static void *creator_racy(void *arg) {
    (void)arg;
    for (int i = 0; i < 300 && !atomic_load(&g_stop); i++) {
        int p[2];
        if (pipe(p) != 0) continue;                  // macOS pattern: no CLOEXEC
        atomic_store(&g_pipe_read_fd, p[0]);
        struct timespec ts = {0, 300 * 1000};        // widen the window
        nanosleep(&ts, NULL);
        fcntl(p[0], F_SETFD, FD_CLOEXEC);
        fcntl(p[1], F_SETFD, FD_CLOEXEC);
        atomic_store(&g_pipe_read_fd, -1);
        close(p[0]); close(p[1]);
    }
    return NULL;
}

static void *creator_atomic(void *arg) {
    (void)arg;
    for (int i = 0; i < 300 && !atomic_load(&g_stop); i++) {
        int p[2];
        if (pipe2(p, O_CLOEXEC) != 0) continue;      // Linux atomic pattern
        atomic_store(&g_pipe_read_fd, p[0]);
        struct timespec ts = {0, 300 * 1000};
        nanosleep(&ts, NULL);
        atomic_store(&g_pipe_read_fd, -1);
        close(p[0]); close(p[1]);
    }
    return NULL;
}

// checkfd <fd>: probe helper run as the stranger's exec image. Exit 42
// iff <fd> is open and a pipe in the exec'd image. (Checking before exec
// would measure fork inheritance only; FD_CLOEXEC acts at exec.)
static int mode_checkfd(const char *s) {
    int fd = atoi(s);
    struct stat st;
    if (fd >= 3 && fstat(fd, &st) == 0 && S_ISFIFO(st.st_mode)) return 42;
    return 0;
}

static void *spawner(void *arg) {
    (void)arg;
    while (!atomic_load(&g_stop)) {
        int target = atomic_load(&g_pipe_read_fd);
        pid_t pid = fork();
        if (pid == 0) {
            char num[16];
            snprintf(num, sizeof num, "%d", target);
            execl("/proc/self/exe", "probe_fd", "checkfd", num, (char *)NULL);
            _exit(0);
        }
        int status; waitpid(pid, &status, 0);
        atomic_fetch_add(&g_spawns, 1);
        if (WIFEXITED(status) && WEXITSTATUS(status) == 42)
            atomic_fetch_add(&g_captures, 1);
    }
    return NULL;
}

static int run_race(int atomic_pattern, const char *label) {
    atomic_store(&g_pipe_read_fd, -1);
    atomic_store(&g_captures, 0);
    atomic_store(&g_spawns, 0);
    atomic_store(&g_stop, 0);
    pthread_t c, s;
    pthread_create(&c, NULL, atomic_pattern ? creator_atomic : creator_racy, NULL);
    pthread_create(&s, NULL, spawner, NULL);
    pthread_join(c, NULL);
    atomic_store(&g_stop, 1);
    pthread_join(s, NULL);
    printf("%s: stranger spawns=%d captures=%d\n", label,
           atomic_load(&g_spawns), atomic_load(&g_captures));
    return 0;
}

// eof: a stranger child inherits the write end of a non-CLOEXEC pipe and
// sleeps; the reader's EOF is delayed. CLOEXEC control: EOF is immediate.
static double now_s(void) {
    struct timespec ts; clock_gettime(CLOCK_MONOTONIC, &ts);
    return ts.tv_sec + ts.tv_nsec / 1e9;
}

static int run_eof(int cloexec) {
    int p[2];
    if (cloexec) { if (pipe2(p, O_CLOEXEC) != 0) return 1; }
    else if (pipe(p) != 0) return 1;
    pid_t pid = fork();
    if (pid == 0) {
        // stranger: exec /bin/true immediately (CLOEXEC case) or, in the
        // non-CLOEXEC case, the fd survives exec into a sleeper image:
        // emulate by sleeping in-process before _exit via /bin/sleep exec
        if (!cloexec) {
            execl("/bin/sleep", "sleep", "1", (char *)NULL);
        }
        _exit(0);
    }
    close(p[1]);  // parent closes its write end at once
    double t0 = now_s();
    char b; ssize_t r;
    do { r = read(p[0], &b, 1); } while (r > 0);
    double dt = now_s() - t0;
    int status; waitpid(pid, &status, 0);
    printf("%s: EOF after %.3f s\n", cloexec ? "pipe2(O_CLOEXEC)" : "pipe() no CLOEXEC", dt);
    close(p[0]);
    return 0;
}

// sweep-bench <bound>: time a marking sweep fcntl(F_SETFD, FD_CLOEXEC)
// over [3, bound) on mostly-invalid fds (the macOS fallback shape) and a
// single close_range call, for an order-of-magnitude cost comparison.
// Linux-measured analogue only; not macOS evidence.
static int mode_sweep_bench(const char *s) {
    int bound = atoi(s);
    double t0 = now_s();
    for (int fd = 3; fd < bound; fd++) fcntl(fd, F_SETFD, FD_CLOEXEC);
    double dt_mark = now_s() - t0;
    t0 = now_s();
    syscall(SYS_close_range, 3u, ~0u, 0u);
    double dt_range = now_s() - t0;
    printf("marking sweep [3,%d): %.3f s; close_range(3,~0U): %.6f s\n",
           bound, dt_mark, dt_range);
    return 0;
}

int main(int argc, char **argv) {
    if (argc < 2) { fprintf(stderr, "usage: probe_fd <mode>\n"); return 2; }
    if (strcmp(argv[1], "report") == 0) return mode_report();
    if (strcmp(argv[1], "checkfd") == 0 && argc >= 3) return mode_checkfd(argv[2]);
    if (strcmp(argv[1], "sweep-bench") == 0 && argc >= 3) return mode_sweep_bench(argv[2]);
    if (strcmp(argv[1], "fwd-base") == 0) return run_fwd(0);
    if (strcmp(argv[1], "fwd-close") == 0) return run_fwd(1);
    if (strcmp(argv[1], "fwd-high") == 0) return mode_high();
    if (strcmp(argv[1], "rev-race") == 0) {
        run_race(0, "pipe()+delay+fcntl (macOS pattern simulated)");
        run_race(1, "pipe2(O_CLOEXEC) (Linux production pattern)");
        return 0;
    }
    if (strcmp(argv[1], "eof") == 0) {
        run_eof(0);
        run_eof(1);
        return 0;
    }
    fprintf(stderr, "unknown mode %s\n", argv[1]);
    return 2;
}
