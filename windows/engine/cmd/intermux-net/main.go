// intermux-net is the InterMux engine for Windows. InterMux.exe installs it
// into Program Files and registers it as the InterMuxEngine service; the
// service serves \\.\pipe\InterMux\engine for every signed-in user.
package main

import (
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"log"
	"os"
	"os/signal"
	"path/filepath"
	"runtime"
	"runtime/debug"
	"syscall"

	"github.com/Rishi-Bhati/intermux/windows/engine/internal/engine"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/ipc"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/journal"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/nics"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/service"
	"github.com/Rishi-Bhati/intermux/windows/engine/internal/tun"
)

const usage = "usage: intermux-net <service run|daemon|recover|check|interfaces|version>"

func init() {
	// Lock down DLL search directories before loading any optional DLLs.
	_ = tun.InitDLLSearchPolicy()
}

func main() {
	os.Exit(run(os.Args[1:]))
}

func run(args []string) int {
	if len(args) == 0 {
		fmt.Fprintln(os.Stderr, usage)
		return 2
	}
	sub, rest := args[0], args[1:]
	switch sub {
	case "version":
		fmt.Printf("intermux-net %s (%s/%s)\n", engine.Version, runtime.GOOS, runtime.GOARCH)
		return 0
	case "check":
		return runCheck()
	case "interfaces":
		return runInterfaces(rest)
	case "service":
		if len(rest) != 1 || rest[0] != "run" {
			fmt.Fprintln(os.Stderr, "usage: intermux-net service run  (InterMux.exe --setup installs the service)")
			return 2
		}
		return runService()
	case "daemon":
		return runDaemon(rest)
	case "recover":
		return runRecover()
	default:
		fmt.Fprintf(os.Stderr, "unknown subcommand: %s\n%s\n", sub, usage)
		return 2
	}
}

// serveEngine runs the engine and the all-users pipe until ctx ends.
func serveEngine(ctx context.Context, mtu uint32) (err error) {
	exe, err := os.Executable()
	if err != nil {
		return fmt.Errorf("cannot determine executable path: %w", err)
	}
	// The engine runs as SYSTEM, so its files must not be user-writable.
	if err := ipc.VerifyAdminOnlyInstall(exe); err != nil {
		return fmt.Errorf("refusing to start: %w", err)
	}
	// Undo whatever a previous run left behind before touching anything.
	if rerr := journal.Recover(journal.DefaultPath()); rerr != nil {
		log.Printf("recover from journal: %v", rerr)
	}
	log.Printf("engine %s starting (%s/%s, pid %d)", engine.Version, runtime.GOOS, runtime.GOARCH, os.Getpid())

	eng := engine.New(engine.Config{Mode: "wintun", EnforceSID: true})
	defer func() {
		if r := recover(); r != nil {
			err = fmt.Errorf("panic in engine: %v", r)
		}
		_ = eng.Close()
	}()
	// Capture is lazy: the adapter comes up with the first binding.
	if err := eng.StartWintun(mtu); err != nil {
		return fmt.Errorf("Wintun initialization failed: %w", err)
	}
	log.Printf("engine ready; serving the pipe for signed-in users")
	err = ipc.ServeEnginePipe(ctx, ipc.NewServiceHandler(eng, exe))
	log.Printf("engine stopping: %v", err)
	return err
}

func runService() int {
	closeLog := redirectToLog()
	defer closeLog()
	err := service.Run(func(ctx context.Context) error {
		return serveEngine(ctx, tun.DefaultMTU)
	})
	if err != nil {
		log.Printf("service: %v", err)
		return 1
	}
	log.Printf("service stopped")
	return 0
}

// runDaemon runs the same engine in the foreground, for debugging as admin.
func runDaemon(args []string) int {
	fs := flag.NewFlagSet("daemon", flag.ContinueOnError)
	mtu := fs.Uint("mtu", tun.DefaultMTU, "Wintun MTU")
	if err := fs.Parse(args); err != nil {
		return 2
	}
	ctx, cancel := signal.NotifyContext(context.Background(), os.Interrupt, syscall.SIGTERM)
	defer cancel()
	if err := serveEngine(ctx, uint32(*mtu)); err != nil {
		fmt.Fprintln(os.Stderr, err)
		return 1
	}
	return 0
}

func runRecover() int {
	path := journal.DefaultPath()
	if err := journal.Recover(path); err != nil {
		fmt.Fprintf(os.Stderr, "recover failed: %v\n", err)
		return 1
	}
	fmt.Printf("recovered network changes recorded in %s\n", path)
	return 0
}

// redirectToLog sends stderr, stdout, the log package and crash output to %ProgramData%\InterMux\logs\engine.log,
// keeping one previous file once it passes 5 MiB.
func redirectToLog() func() {
	base := os.Getenv("ProgramData")
	if base == "" {
		return func() {}
	}
	// First, because it also gives access back to a log that an older engine locked everyone out of.
	_ = journal.SecureDir(filepath.Join(base, "InterMux"))
	dir := filepath.Join(base, "InterMux", "logs")
	if err := os.MkdirAll(dir, 0o755); err != nil {
		return func() {}
	}
	path := filepath.Join(dir, "engine.log")
	if fi, err := os.Stat(path); err == nil && fi.Size() > 5<<20 {
		_ = os.Rename(path, path+".1")
	}
	f, err := os.OpenFile(path, os.O_CREATE|os.O_WRONLY|os.O_APPEND, 0o644)
	if err != nil {
		return func() {}
	}
	os.Stderr = f
	os.Stdout = f
	// The log package captured the original stderr at start-up, which goes nowhere under the
	// service manager, so point it at the file too.
	log.SetOutput(f)
	log.SetFlags(log.LstdFlags | log.Lmicroseconds)
	// Panics and fatal runtime errors also land in the file instead of vanishing.
	_ = debug.SetCrashOutput(f, debug.CrashOptions{})
	return func() { _ = f.Close() }
}

func runCheck() int {
	exe, _ := os.Executable()
	dirErr := ipc.VerifyAdminOnlyInstall(exe)
	wintunPath := filepath.Join(filepath.Dir(exe), "wintun.dll")
	wintunErr := tun.VerifyWintunDLL(wintunPath)
	prov := &nics.SystemProvider{ExcludeAdapterName: tun.DefaultAdapterName}
	nicList, nicErr := prov.List(context.Background(), true)

	out := map[string]any{
		"version":         engine.Version,
		"os":              runtime.GOOS,
		"arch":            runtime.GOARCH,
		"exe_path":        exe,
		"admin_dir_ok":    dirErr == nil,
		"admin_dir_error": errStr(dirErr),
		"wintun_path":     wintunPath,
		"wintun_ok":       wintunErr == nil,
		"wintun_error":    errStr(wintunErr),
		"nic_count":       len(nicList),
		"nic_error":       errStr(nicErr),
	}
	enc, _ := json.MarshalIndent(out, "", "  ")
	fmt.Println(string(enc))
	if dirErr != nil || wintunErr != nil {
		return 1
	}
	return 0
}

func errStr(err error) string {
	if err == nil {
		return ""
	}
	return err.Error()
}

func runInterfaces(args []string) int {
	fs := flag.NewFlagSet("interfaces", flag.ContinueOnError)
	all := fs.Bool("all", false, "include non-bindable adapters")
	if err := fs.Parse(args); err != nil {
		return 2
	}
	prov := &nics.SystemProvider{ExcludeAdapterName: tun.DefaultAdapterName}
	list, err := prov.List(context.Background(), *all)
	if err != nil {
		fmt.Fprintf(os.Stderr, "interfaces error: %v\n", err)
		return 1
	}
	enc, _ := json.Marshal(map[string]any{"interfaces": list})
	fmt.Println(string(enc))
	return 0
}
