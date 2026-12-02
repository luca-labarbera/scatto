// scatto-go-importer is a standalone, standard-library-only syntax inventory
// tool. It never loads packages, runs generators, or executes source code.
package main

import (
	"crypto/sha256"
	"encoding/hex"
	"encoding/json"
	"errors"
	"flag"
	"fmt"
	"go/ast"
	"go/constant"
	"go/format"
	"go/importer"
	"go/parser"
	"go/token"
	"go/types"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"runtime"
	"sort"
	"strconv"
	"strings"
	"unicode"
	"unicode/utf8"
)

const (
	importerVersion       = "0.12.0"
	protocolVersion       = 2
	maxSourceFiles        = 50_000
	maxSourceBytes        = int64(512 << 20)
	maxWorkspaceBytes     = int64(1 << 20)
	maxBoolPredicateDepth = 64
	maxFileBytes          = int64(16 << 20)
)

type importerInfo struct {
	Name     string `json:"name"`
	Version  string `json:"version"`
	Protocol int    `json:"protocol"`
}

type manifest struct {
	Schema         int          `json:"schema"`
	SourceLanguage string       `json:"source_language"`
	Importer       importerInfo `json:"importer"`
	SnapshotHash   string       `json:"snapshot_hash"`
	Modules        []moduleInfo `json:"modules"`
	LicenseFiles   []fileRecord `json:"license_files"`
}

type moduleInfo struct {
	Path          string          `json:"path"`
	ModulePath    string          `json:"module_path,omitempty"`
	GoVersion     string          `json:"go_version,omitempty"`
	SHA256        string          `json:"sha256"`
	Requires      map[string]bool `json:"-"`
	Toolchain     string          `json:"-"`
	HasReplace    bool            `json:"-"`
	HasExclude    bool            `json:"-"`
	MetadataError string          `json:"-"`
}

type workspaceInfo struct {
	GoVersion string
	Toolchain string
	UseDirs   []string
}

type fileRecord struct {
	Path   string `json:"path"`
	SHA256 string `json:"sha256"`
}

type inventory struct {
	Schema       int           `json:"schema"`
	SnapshotHash string        `json:"snapshot_hash"`
	Analysis     string        `json:"analysis"`
	Files        []goFile      `json:"files"`
	SpecialFiles []specialFile `json:"special_files"`
	Diagnostics  []diagnostic  `json:"diagnostics"`
}

type migrationIR struct {
	Schema            int         `json:"schema"`
	SnapshotHash      string      `json:"snapshot_hash"`
	Analysis          string      `json:"analysis"`
	GoToolchain       string      `json:"go_toolchain"`
	ResolvedPackages  int         `json:"resolved_packages"`
	BlockedPackages   int         `json:"blocked_packages"`
	RewriteCandidates int         `json:"rewrite_candidates"`
	ConversionOrder   []string    `json:"conversion_order"`
	Packages          []packageIR `json:"packages"`
}

type packageIR struct {
	ImportPath  string     `json:"import_path"`
	Directory   string     `json:"directory"`
	Name        string     `json:"name"`
	Status      string     `json:"status"`
	Reasons     []string   `json:"reasons"`
	Diagnostics []string   `json:"diagnostics"`
	DependsOn   []string   `json:"depends_on"`
	Symbols     []irSymbol `json:"symbols"`
}

type irSymbol struct {
	ID               string            `json:"id"`
	SourcePath       string            `json:"source_path"`
	Kind             string            `json:"kind"`
	Name             string            `json:"name"`
	Receiver         string            `json:"receiver,omitempty"`
	Exported         bool              `json:"exported"`
	StartByte        int               `json:"start_byte"`
	EndByte          int               `json:"end_byte"`
	Status           string            `json:"status"`
	Reason           string            `json:"reason,omitempty"`
	GoType           string            `json:"go_type,omitempty"`
	ConstantValue    string            `json:"constant_value,omitempty"`
	RewriteCandidate *rewriteCandidate `json:"rewrite_candidate,omitempty"`
}

type rewriteCandidate struct {
	RuleID          string `json:"rule_id"`
	TargetName      string `json:"target_name"`
	TargetSource    string `json:"target_source"`
	ErrorType       string `json:"error_type,omitempty"`
	SentinelName    string `json:"sentinel_name,omitempty"`
	SentinelTag     string `json:"sentinel_tag,omitempty"`
	SentinelMessage string `json:"sentinel_message,omitempty"`
	ErrorOperator   string `json:"error_operator,omitempty"`
	ErrorThreshold  *int64 `json:"error_threshold,omitempty"`
}

type goFile struct {
	Path             string        `json:"path"`
	SHA256           string        `json:"sha256"`
	Package          string        `json:"package,omitempty"`
	Test             bool          `json:"test"`
	Generated        bool          `json:"generated"`
	BuildConstraints []string      `json:"build_constraints,omitempty"`
	Imports          []importSpec  `json:"imports"`
	Declarations     []declaration `json:"declarations"`
	GoGenerate       []string      `json:"go_generate,omitempty"`
	HasUnsafe        bool          `json:"has_unsafe"`
	UsesCgo          bool          `json:"uses_cgo"`
	ParseError       string        `json:"parse_error,omitempty"`
}

type importSpec struct {
	Path  string `json:"path"`
	Alias string `json:"alias,omitempty"`
}

type declaration struct {
	Name      string `json:"name"`
	Kind      string `json:"kind"`
	Exported  bool   `json:"exported"`
	Receiver  string `json:"receiver,omitempty"`
	StartByte int    `json:"start_byte"`
	EndByte   int    `json:"end_byte"`
	Signature string `json:"signature,omitempty"`
}

type specialFile struct {
	Path   string `json:"path"`
	Kind   string `json:"kind"`
	SHA256 string `json:"sha256"`
}

type diagnostic struct {
	Path    string `json:"path"`
	Kind    string `json:"kind"`
	Message string `json:"message"`
}

func main() {
	if len(os.Args) == 3 && os.Args[1] == "--version" && os.Args[2] == "--json" {
		_ = json.NewEncoder(os.Stdout).Encode(map[string]any{
			"schema": 1, "name": "scatto-go-importer", "version": importerVersion, "protocol": protocolVersion,
		})
		return
	}
	if err := run(os.Args[1:]); err != nil {
		fmt.Fprintln(os.Stderr, "scatto-go-importer:", err)
		os.Exit(2)
	}
}

func run(args []string) error {
	if len(args) == 0 || args[0] != "scan" {
		return errors.New("usage: scatto-go-importer scan --root DIR --out DIR")
	}
	flags := flag.NewFlagSet("scan", flag.ContinueOnError)
	flags.SetOutput(os.Stderr)
	rootArg := flags.String("root", "", "read-only Go source root")
	outArg := flags.String("out", "", "new migration output directory")
	if err := flags.Parse(args[1:]); err != nil {
		return err
	}
	if flags.NArg() != 0 || *rootArg == "" || *outArg == "" {
		return errors.New("scan requires --root DIR and --out DIR")
	}
	rootAbsolute, err := filepath.Abs(*rootArg)
	if err != nil {
		return fmt.Errorf("resolve source root: %w", err)
	}
	root, err := filepath.EvalSymlinks(rootAbsolute)
	if err != nil {
		return fmt.Errorf("resolve source root: %w", err)
	}
	info, err := os.Stat(root)
	if err != nil || !info.IsDir() {
		return errors.New("source root must be a readable directory")
	}
	out, parent, err := prepareOutputPath(*outArg)
	if err != nil {
		return err
	}
	if pathsOverlap(root, out) {
		return errors.New("source and output directories must not overlap")
	}
	if _, err := os.Lstat(out); err == nil {
		return errors.New("output directory already exists; choose a new empty path")
	} else if !errors.Is(err, os.ErrNotExist) {
		return fmt.Errorf("inspect output path: %w", err)
	}

	result, err := scan(root)
	if err != nil {
		return err
	}
	tmp, err := os.MkdirTemp(parent, ".scatto-go-importer-")
	if err != nil {
		return fmt.Errorf("create staging directory: %w", err)
	}
	defer os.RemoveAll(tmp)
	if err := writeJSON(filepath.Join(tmp, "manifest.json"), result.manifest); err != nil {
		return err
	}
	if err := writeJSON(filepath.Join(tmp, "inventory.json"), result.inventory); err != nil {
		return err
	}
	if err := writeJSON(filepath.Join(tmp, "migration-ir.json"), result.ir); err != nil {
		return err
	}
	if err := os.Rename(tmp, out); err != nil {
		return fmt.Errorf("publish inventory: %w", err)
	}
	return json.NewEncoder(os.Stdout).Encode(map[string]any{
		"schema": 2, "status": "scanned", "snapshot_hash": result.manifest.SnapshotHash,
		"files": len(result.inventory.Files), "symbols": result.symbols,
		"blocked_files":      result.blocked,
		"resolved_packages":  result.ir.ResolvedPackages,
		"blocked_packages":   result.ir.BlockedPackages,
		"rewrite_candidates": result.ir.RewriteCandidates,
	})
}

type scanResult struct {
	manifest  manifest
	inventory inventory
	ir        migrationIR
	symbols   int
	blocked   int
}

func scan(root string) (scanResult, error) {
	if info, err := os.Lstat(filepath.Join(root, "go.work")); err == nil {
		if info.Mode()&os.ModeSymlink != 0 || !info.Mode().IsRegular() {
			return scanResult{}, errors.New("root go.work must be a regular non-symlink file")
		}
	} else if !errors.Is(err, os.ErrNotExist) {
		return scanResult{}, fmt.Errorf("inspect root go.work: %w", err)
	}
	fset := token.NewFileSet()
	rootDir, err := os.OpenRoot(root)
	if err != nil {
		return scanResult{}, fmt.Errorf("open source root: %w", err)
	}
	defer rootDir.Close()
	result := scanResult{inventory: inventory{
		Schema: 1, Analysis: "go_syntax_only", Files: []goFile{},
		SpecialFiles: []specialFile{}, Diagnostics: []diagnostic{},
	}}
	var moduleFiles []moduleInfo
	var workspace *workspaceInfo
	licenseFiles := []fileRecord{}
	var digestLines []string
	var totalBytes int64
	fileCount := 0
	err = filepath.WalkDir(root, func(path string, entry fs.DirEntry, walkErr error) error {
		if walkErr != nil {
			return walkErr
		}
		rel, err := filepath.Rel(root, path)
		if err != nil {
			return err
		}
		rel = filepath.ToSlash(rel)
		if entry.IsDir() && path != root && excludedDirectory(entry.Name()) {
			return filepath.SkipDir
		}
		if entry.Type()&fs.ModeSymlink != 0 {
			return nil
		}
		if entry.IsDir() {
			return nil
		}
		if !entry.Type().IsRegular() {
			return nil
		}
		ext := strings.ToLower(filepath.Ext(entry.Name()))
		if !isInterestingFile(entry.Name(), ext) {
			return nil
		}
		data, err := readSourceFile(rootDir, root, rel)
		if err != nil {
			return err
		}
		totalBytes += int64(len(data))
		if totalBytes > maxSourceBytes {
			return fmt.Errorf("source inventory exceeds the %d-byte total limit", maxSourceBytes)
		}
		sum := sha256.Sum256(data)
		hash := hex.EncodeToString(sum[:])
		digestLines = append(digestLines, rel+"\x00"+hash)
		switch {
		case entry.Name() == "go.mod":
			modulePath, goVersion, parseErr := parseModuleHeader(data)
			if parseErr != nil {
				return fmt.Errorf("%s: %w", rel, parseErr)
			}
			requires, toolchain, hasReplace, hasExclude, metadataErr := parseModuleWorkspaceDirectives(data)
			metadataError := ""
			if metadataErr != nil {
				metadataError = metadataErr.Error()
			}
			moduleFiles = append(moduleFiles, moduleInfo{
				Path: rel, ModulePath: modulePath, GoVersion: goVersion, SHA256: hash,
				Requires: requires, Toolchain: toolchain, HasReplace: hasReplace, HasExclude: hasExclude, MetadataError: metadataError,
			})
		case entry.Name() == "go.work" && rel == "go.work":
			parsed, parseErr := parseWorkspaceFile(data)
			if parseErr != nil {
				return fmt.Errorf("go.work: %w", parseErr)
			}
			workspace = &parsed
			result.inventory.SpecialFiles = append(result.inventory.SpecialFiles, specialFile{Path: rel, Kind: "go_workspace", SHA256: hash})
		case isLicenseName(entry.Name()):
			licenseFiles = append(licenseFiles, fileRecord{Path: rel, SHA256: hash})
		case entry.Name() == "go.work" || entry.Name() == "go.work.sum" || entry.Name() == "go.sum":
			kind := "go_workspace"
			if entry.Name() == "go.sum" || entry.Name() == "go.work.sum" {
				kind = "go_checksum_file"
			}
			result.inventory.SpecialFiles = append(result.inventory.SpecialFiles, specialFile{Path: rel, Kind: kind, SHA256: hash})
		case ext == ".go":
			fileCount++
			if fileCount > maxSourceFiles {
				return fmt.Errorf("source inventory exceeds the %d-file limit", maxSourceFiles)
			}
			file, parseErr := parseGoFile(fset, rel, data)
			if parseErr != "" {
				result.blocked++
				result.inventory.Diagnostics = append(result.inventory.Diagnostics, diagnostic{Path: rel, Kind: "parse_error", Message: parseErr})
			}
			result.symbols += len(file.Declarations)
			result.inventory.Files = append(result.inventory.Files, file)
		default:
			kind := map[string]string{".s": "go_assembly", ".c": "c_source", ".h": "c_header", ".syso": "native_object"}[ext]
			result.inventory.SpecialFiles = append(result.inventory.SpecialFiles, specialFile{Path: rel, Kind: kind, SHA256: hash})
		}
		return nil
	})
	if err != nil {
		return scanResult{}, fmt.Errorf("scan source tree: %w", err)
	}
	sort.Slice(moduleFiles, func(i, j int) bool { return moduleFiles[i].Path < moduleFiles[j].Path })
	sort.Slice(licenseFiles, func(i, j int) bool { return licenseFiles[i].Path < licenseFiles[j].Path })
	sort.Slice(result.inventory.Files, func(i, j int) bool { return result.inventory.Files[i].Path < result.inventory.Files[j].Path })
	sort.Slice(result.inventory.SpecialFiles, func(i, j int) bool {
		return result.inventory.SpecialFiles[i].Path < result.inventory.SpecialFiles[j].Path
	})
	sort.Slice(result.inventory.Diagnostics, func(i, j int) bool {
		return result.inventory.Diagnostics[i].Path < result.inventory.Diagnostics[j].Path
	})
	if len(moduleFiles) == 0 {
		return scanResult{}, errors.New("source root contains no go.mod; select a Go module root")
	}
	var selectedWorkspaceModules map[string]bool
	if workspace != nil {
		selectedWorkspaceModules, err = selectWorkspaceModules(root, *workspace, moduleFiles)
		if err != nil {
			return scanResult{}, fmt.Errorf("go.work: %w", err)
		}
	}
	sort.Strings(digestLines)
	digest := sha256.Sum256([]byte(strings.Join(digestLines, "\n")))
	snapshot := hex.EncodeToString(digest[:])
	result.manifest = manifest{
		Schema: 1, SourceLanguage: "go", Importer: importerInfo{Name: "scatto-go-importer", Version: importerVersion, Protocol: protocolVersion},
		SnapshotHash: snapshot, Modules: moduleFiles, LicenseFiles: licenseFiles,
	}
	result.inventory.SnapshotHash = snapshot
	result.ir = buildMigrationIR(rootDir, root, result.inventory, moduleFiles, snapshot, selectedWorkspaceModules)
	return result, nil
}

type sourcePackage struct {
	directory string
	name      string
	paths     []string
	reasons   map[string]bool
}

type packageCheck struct {
	state   string
	result  packageIR
	checked *types.Package
	err     error
}

type migrationTypeResolver struct {
	rootDir          *os.Root
	root             string
	filesByPath      map[string]goFile
	groups           map[string]*sourcePackage
	modules          []moduleInfo
	workspaceModules map[string]bool
	packagePaths     map[string][]string
	checks           map[string]*packageCheck
	standardImporter types.Importer
}

func buildMigrationIR(rootDir *os.Root, root string, inv inventory, modules []moduleInfo, snapshot string, workspaceModules map[string]bool) migrationIR {
	ir := migrationIR{
		Schema: 1, SnapshotHash: snapshot, Analysis: "partial_go_types_v1",
		GoToolchain: runtime.Version(), ConversionOrder: []string{}, Packages: []packageIR{},
	}
	groups := make(map[string]*sourcePackage)
	packageNames := make(map[string]map[string]bool)
	filesByPath := make(map[string]goFile, len(inv.Files))
	for _, file := range inv.Files {
		filesByPath[file.Path] = file
		if file.Test || file.Package == "" {
			continue
		}
		directory := filepath.ToSlash(filepath.Dir(filepath.FromSlash(file.Path)))
		if directory == "." {
			directory = ""
		}
		key := directory + "\x00" + file.Package
		group := groups[key]
		if group == nil {
			group = &sourcePackage{directory: directory, name: file.Package, reasons: make(map[string]bool)}
			groups[key] = group
		}
		group.paths = append(group.paths, file.Path)
		if workspaceModules != nil {
			module := moduleForDirectory(group.directory, modules)
			if module == nil || !workspaceModules[module.Path] {
				group.reasons["module_not_selected_by_go_workspace"] = true
			}
		}
		if packageNames[directory] == nil {
			packageNames[directory] = make(map[string]bool)
		}
		packageNames[directory][file.Package] = true
		if file.ParseError != "" {
			group.reasons["syntax_error"] = true
		}
		if len(file.BuildConstraints) > 0 {
			group.reasons["build_constraints_require_target_selection"] = true
		}
		if file.Generated {
			group.reasons["generated_source_requires_review"] = true
		}
		if file.HasUnsafe || file.UsesCgo {
			group.reasons["unsafe_or_cgo_source"] = true
		}
		for _, imported := range file.Imports {
			if imported.Path == "unsafe" || imported.Path == "C" {
				group.reasons["unsafe_or_cgo_source"] = true
			} else if !isStandardLibraryImport(imported.Path) &&
				!isSameModuleImport(group.directory, imported.Path, modules) &&
				!isSelectedWorkspaceImport(group.directory, imported.Path, modules, workspaceModules) {
				group.reasons["third_party_import_requires_module_resolution"] = true
			}
		}
		if isPlatformSpecificGoFile(file.Path) {
			group.reasons["platform_specific_source_requires_target_selection"] = true
		}
	}
	for _, special := range inv.SpecialFiles {
		switch special.Kind {
		case "go_assembly", "c_source", "c_header", "native_object":
			directory := filepath.ToSlash(filepath.Dir(filepath.FromSlash(special.Path)))
			if directory == "." {
				directory = ""
			}
			for key, group := range groups {
				if group.directory == directory {
					group.reasons["native_files_require_manual_review"] = true
					groups[key] = group
				}
			}
		}
	}
	keys := make([]string, 0, len(groups))
	for key := range groups {
		keys = append(keys, key)
	}
	sort.Slice(keys, func(i, j int) bool {
		left, right := groups[keys[i]], groups[keys[j]]
		if left.directory == right.directory {
			return left.name < right.name
		}
		return left.directory < right.directory
	})
	resolver := &migrationTypeResolver{
		rootDir: rootDir, root: root, filesByPath: filesByPath, groups: groups,
		modules: modules, workspaceModules: workspaceModules,
		packagePaths: make(map[string][]string), checks: make(map[string]*packageCheck),
		standardImporter: standardLibraryImporter{delegate: importer.Default()},
	}
	for key, group := range groups {
		importPath := packageImportPath(group.directory, modules)
		resolver.packagePaths[importPath] = append(resolver.packagePaths[importPath], key)
	}
	for _, key := range keys {
		group := groups[key]
		sort.Strings(group.paths)
		if len(packageNames[group.directory]) > 1 {
			group.reasons["multiple_package_names_in_directory"] = true
		}
		result, _, _ := resolver.checkPackage(key)
		ir.Packages = append(ir.Packages, result)
		if result.Status == "resolved" {
			ir.ResolvedPackages++
		} else {
			ir.BlockedPackages++
		}
		for _, symbol := range result.Symbols {
			if symbol.RewriteCandidate != nil {
				ir.RewriteCandidates++
			}
		}
	}
	ir.ConversionOrder = dependencyFirstOrder(ir.Packages)
	return ir
}

func (r *migrationTypeResolver) checkPackage(key string) (packageIR, *types.Package, error) {
	if check, ok := r.checks[key]; ok {
		if check.state == "checking" {
			return packageIR{}, nil, fmt.Errorf("local import cycle reaches %s", key)
		}
		return check.result, check.checked, check.err
	}
	check := &packageCheck{state: "checking"}
	r.checks[key] = check
	group := r.groups[key]
	check.result, check.checked, check.err = r.analyzePackage(group)
	check.state = "checked"
	return check.result, check.checked, check.err
}

func (r *migrationTypeResolver) analyzePackage(group *sourcePackage) (packageIR, *types.Package, error) {
	paths := append([]string(nil), group.paths...)
	reasons := sortedKeys(group.reasons)
	result := packageIR{
		ImportPath: packageImportPath(group.directory, r.modules),
		Directory:  group.directory, Name: group.name, Status: "blocked",
		Reasons: reasons, Diagnostics: []string{}, DependsOn: []string{}, Symbols: []irSymbol{},
	}
	fset := token.NewFileSet()
	asts := make([]*ast.File, 0, len(paths))
	for _, path := range paths {
		if r.filesByPath[path].ParseError != "" {
			continue
		}
		source, err := readSourceFile(r.rootDir, r.root, path)
		if err != nil {
			result.Reasons = appendUnique(result.Reasons, "source_changed_or_unreadable_during_type_check")
			result.Diagnostics = append(result.Diagnostics, path+": source changed or became unreadable during type analysis")
			continue
		}
		sum := sha256.Sum256(source)
		if hex.EncodeToString(sum[:]) != r.filesByPath[path].SHA256 {
			result.Reasons = appendUnique(result.Reasons, "source_changed_during_type_check")
			continue
		}
		parsed, err := parser.ParseFile(fset, path, source, parser.ParseComments|parser.AllErrors)
		if err != nil {
			result.Reasons = appendUnique(result.Reasons, "syntax_error")
			result.Diagnostics = append(result.Diagnostics, err.Error())
			continue
		}
		for _, imported := range r.filesByPath[path].Imports {
			if isSameModuleImport(group.directory, imported.Path, r.modules) ||
				isSelectedWorkspaceImport(group.directory, imported.Path, r.modules, r.workspaceModules) {
				result.DependsOn = appendUnique(result.DependsOn, imported.Path)
			}
		}
		asts = append(asts, parsed)
	}
	sort.Strings(result.DependsOn)
	if len(asts) == 0 {
		result.Reasons = sortedUnique(result.Reasons)
		result.Diagnostics = sortedUnique(result.Diagnostics)
		result.Symbols = blockedSymbols(group, r.filesByPath, result.Reasons)
		return result, nil, fmt.Errorf("package has no type-checkable sources")
	}
	if len(result.Reasons) == 0 {
		var diagnostics []string
		info := &types.Info{
			Types:      make(map[ast.Expr]types.TypeAndValue),
			Defs:       make(map[*ast.Ident]types.Object),
			Uses:       make(map[*ast.Ident]types.Object),
			Selections: make(map[*ast.SelectorExpr]*types.Selection),
		}
		config := types.Config{
			GoVersion: packageGoVersion(group.directory, r.modules),
			Importer:  workspaceImporter{resolver: r, current: group},
			Error: func(err error) {
				if len(diagnostics) < 12 {
					diagnostics = append(diagnostics, err.Error())
				}
			},
		}
		importPath := packageImportPath(group.directory, r.modules)
		checked, err := config.Check(importPath, fset, asts, info)
		if err != nil {
			result.Reasons = appendUnique(result.Reasons, "go_type_check_failed")
			result.Diagnostics = append(result.Diagnostics, diagnostics...)
		} else {
			result.Status = "resolved"
			result.Symbols = resolvedSymbols(group, r.filesByPath, asts, fset, info, checked)
			resolveCandidateCollisions(result.Symbols)
			return result, checked, nil
		}
	}
	result.Reasons = sortedUnique(result.Reasons)
	result.Diagnostics = sortedUnique(result.Diagnostics)
	result.Symbols = blockedSymbols(group, r.filesByPath, result.Reasons)
	return result, nil, fmt.Errorf("package blocked: %s", strings.Join(result.Reasons, ", "))
}

type workspaceImporter struct {
	resolver *migrationTypeResolver
	current  *sourcePackage
}

func (i workspaceImporter) Import(path string) (*types.Package, error) {
	if isStandardLibraryImport(path) && path != "unsafe" {
		return i.resolver.standardImporter.Import(path)
	}
	if i.resolver.workspaceModules != nil {
		importerPath := packageImportPath(i.current.directory, i.resolver.modules)
		if !internalImportAllowed(importerPath, path) {
			return nil, fmt.Errorf("import %q violates Go internal package visibility and is blocked", path)
		}
	}
	currentModule := moduleForDirectory(i.current.directory, i.resolver.modules)
	if currentModule == nil {
		return nil, fmt.Errorf("current package %q has no module", i.current.directory)
	}
	workspaceModule := workspaceModuleForImport(path, i.resolver.modules, i.resolver.workspaceModules)
	if !importPathWithinModule(currentModule.ModulePath, path) &&
		(!i.resolver.workspaceModules[currentModule.Path] || workspaceModule == nil || !currentModule.Requires[workspaceModule.ModulePath]) {
		return nil, fmt.Errorf("import %q is outside the current module and selected local workspace and is blocked", path)
	}
	keys := i.resolver.packagePaths[path]
	if len(keys) != 1 {
		return nil, fmt.Errorf("local package %q is missing or ambiguous", path)
	}
	target := i.resolver.groups[keys[0]]
	targetModule := moduleForDirectory(target.directory, i.resolver.modules)
	if targetModule == nil {
		return nil, fmt.Errorf("local package %q has no module", path)
	}
	if targetModule.Path != currentModule.Path &&
		(!i.resolver.workspaceModules[currentModule.Path] ||
			!i.resolver.workspaceModules[targetModule.Path] ||
			workspaceModule == nil || workspaceModule.Path != targetModule.Path ||
			!currentModule.Requires[targetModule.ModulePath]) {
		return nil, fmt.Errorf("local package %q crosses a module boundary and is blocked", path)
	}
	_, checked, err := i.resolver.checkPackage(keys[0])
	if err != nil {
		return nil, fmt.Errorf("local package %q is blocked: %w", path, err)
	}
	return checked, nil
}

func isSelectedWorkspaceImport(currentDirectory, importPath string, modules []moduleInfo, selected map[string]bool) bool {
	current := moduleForDirectory(currentDirectory, modules)
	target := workspaceModuleForImport(importPath, modules, selected)
	return current != nil && selected[current.Path] && target != nil &&
		current.Requires[target.ModulePath] &&
		internalImportAllowed(packageImportPath(currentDirectory, modules), importPath)
}

func workspaceModuleForImport(importPath string, modules []moduleInfo, selected map[string]bool) *moduleInfo {
	if selected == nil {
		return nil
	}
	var match *moduleInfo
	for index := range modules {
		module := &modules[index]
		if selected[module.Path] && importPathWithinModule(module.ModulePath, importPath) &&
			(match == nil || len(module.ModulePath) > len(match.ModulePath)) {
			match = module
		}
	}
	return match
}

func internalImportAllowed(importerPath, importedPath string) bool {
	parts := strings.Split(importedPath, "/")
	for index, part := range parts {
		if part != "internal" {
			continue
		}
		if index == 0 {
			return false
		}
		parent := strings.Join(parts[:index], "/")
		if importerPath != parent && !strings.HasPrefix(importerPath, parent+"/") {
			return false
		}
	}
	return true
}

func importPathWithinModule(modulePath, importPath string) bool {
	return modulePath != "" && (importPath == modulePath || strings.HasPrefix(importPath, strings.TrimRight(modulePath, "/")+"/"))
}

func dependencyFirstOrder(packages []packageIR) []string {
	resolved := make(map[string]packageIR)
	for _, pkg := range packages {
		if pkg.Status == "resolved" {
			resolved[pkg.ImportPath] = pkg
		}
	}
	remaining := make(map[string]int, len(resolved))
	dependents := make(map[string][]string)
	for importPath, pkg := range resolved {
		for _, dependency := range pkg.DependsOn {
			if _, ok := resolved[dependency]; !ok {
				continue
			}
			remaining[importPath]++
			dependents[dependency] = append(dependents[dependency], importPath)
		}
	}
	var ready []string
	for importPath := range resolved {
		if remaining[importPath] == 0 {
			ready = append(ready, importPath)
		}
	}
	sort.Strings(ready)
	order := make([]string, 0, len(resolved))
	for len(ready) > 0 {
		current := ready[0]
		ready = ready[1:]
		order = append(order, current)
		sort.Strings(dependents[current])
		for _, dependent := range dependents[current] {
			remaining[dependent]--
			if remaining[dependent] == 0 {
				ready = append(ready, dependent)
				sort.Strings(ready)
			}
		}
	}
	return order
}

func isSameModuleImport(directory, importPath string, modules []moduleInfo) bool {
	module := moduleForDirectory(directory, modules)
	return module != nil && importPathWithinModule(module.ModulePath, importPath)
}

type standardLibraryImporter struct {
	delegate types.Importer
}

func (i standardLibraryImporter) Import(path string) (*types.Package, error) {
	if !isStandardLibraryImport(path) || path == "unsafe" {
		return nil, fmt.Errorf("non-standard or unsafe import %q is blocked", path)
	}
	return i.delegate.Import(path)
}

func isStandardLibraryImport(path string) bool {
	if path == "unsafe" {
		return true
	}
	if path == "" || strings.HasPrefix(path, "/") || strings.Contains(path, "\\") {
		return false
	}
	parts := strings.Split(path, "/")
	for _, part := range parts {
		if part == "" || part == "." || part == ".." {
			return false
		}
	}
	if strings.Contains(parts[0], ".") || parts[0] == "internal" || parts[0] == "vendor" || parts[0] == "cmd" {
		return false
	}
	goRoot, err := filepath.EvalSymlinks(runtime.GOROOT())
	if err != nil {
		return false
	}
	root := filepath.Join(goRoot, "src")
	candidate := filepath.Join(root, filepath.FromSlash(path))
	resolved, err := filepath.EvalSymlinks(candidate)
	if err != nil || !within(root, resolved) {
		return false
	}
	info, err := os.Stat(resolved)
	return err == nil && info.IsDir()
}

func blockedSymbols(group *sourcePackage, filesByPath map[string]goFile, reasons []string) []irSymbol {
	reason := strings.Join(sortedUnique(reasons), ", ")
	var symbols []irSymbol
	for _, path := range group.paths {
		file := filesByPath[path]
		for _, declaration := range file.Declarations {
			symbols = append(symbols, irSymbol{
				ID: symbolID(path, declaration), SourcePath: path, Kind: declaration.Kind,
				Name: declaration.Name, Receiver: declaration.Receiver, Exported: declaration.Exported,
				StartByte: declaration.StartByte, EndByte: declaration.EndByte,
				Status: "blocked", Reason: reason,
			})
		}
	}
	return symbols
}

type errorSentinel struct {
	Name    string
	Variant string
	Message string
	Uses    int
	Written bool
}

func collectErrorSentinels(files []*ast.File, info *types.Info) map[types.Object]errorSentinel {
	sentinels := make(map[types.Object]errorSentinel)
	for _, file := range files {
		for _, declaration := range file.Decls {
			group, ok := declaration.(*ast.GenDecl)
			if !ok || group.Tok != token.VAR {
				continue
			}
			for _, spec := range group.Specs {
				valueSpec, ok := spec.(*ast.ValueSpec)
				if !ok || len(valueSpec.Names) != 1 || len(valueSpec.Values) != 1 {
					continue
				}
				name := valueSpec.Names[0]
				object, ok := info.Defs[name].(*types.Var)
				if !ok || ast.IsExported(name.Name) ||
					!types.Identical(object.Type(), types.Universe.Lookup("error").Type()) {
					continue
				}
				call, ok := valueSpec.Values[0].(*ast.CallExpr)
				if !ok || len(call.Args) != 1 || !isErrorsNewCall(call.Fun, info) {
					continue
				}
				literal, ok := call.Args[0].(*ast.BasicLit)
				if !ok || literal.Kind != token.STRING {
					continue
				}
				message, err := strconv.Unquote(literal.Value)
				if err != nil || len(message) > 4096 || !utf8.ValidString(message) {
					continue
				}
				variant := scattoVariantName(name.Name)
				if !isASCIIGoIdentifier(variant) || scattoKeyword(variant) {
					continue
				}
				sentinels[object] = errorSentinel{Name: name.Name, Variant: variant, Message: message}
			}
		}
	}
	for _, file := range files {
		ast.Inspect(file, func(node ast.Node) bool {
			identifier, ok := node.(*ast.Ident)
			if !ok {
				return true
			}
			object := info.Uses[identifier]
			if sentinel, exists := sentinels[object]; exists {
				sentinel.Uses++
				sentinels[object] = sentinel
			}
			return true
		})
		ast.Inspect(file, func(node ast.Node) bool {
			var left []ast.Expr
			switch statement := node.(type) {
			case *ast.AssignStmt:
				left = statement.Lhs
			case *ast.IncDecStmt:
				left = []ast.Expr{statement.X}
			case *ast.RangeStmt:
				if statement.Tok != token.DEFINE {
					if statement.Key != nil {
						left = append(left, statement.Key)
					}
					if statement.Value != nil {
						left = append(left, statement.Value)
					}
				}
			}
			for _, expression := range left {
				identifier, ok := expression.(*ast.Ident)
				if !ok {
					continue
				}
				object := info.Uses[identifier]
				if sentinel, exists := sentinels[object]; exists {
					sentinel.Written = true
					sentinels[object] = sentinel
				}
			}
			return true
		})
	}
	return sentinels
}

func isErrorsNewCall(expression ast.Expr, info *types.Info) bool {
	selector, ok := expression.(*ast.SelectorExpr)
	if !ok || selector.Sel.Name != "New" {
		return false
	}
	packageName, ok := selector.X.(*ast.Ident)
	if !ok {
		return false
	}
	imported, ok := info.Uses[packageName].(*types.PkgName)
	function, functionOK := info.Uses[selector.Sel].(*types.Func)
	return ok && functionOK && imported.Imported().Path() == "errors" && function.Name() == "New"
}

func resolvedSymbols(group *sourcePackage, filesByPath map[string]goFile, files []*ast.File, fset *token.FileSet, info *types.Info, checked *types.Package) []irSymbol {
	var symbols []irSymbol
	sentinels := collectErrorSentinels(files, info)
	qualifier := func(pkg *types.Package) string {
		if pkg == nil || pkg == checked {
			return ""
		}
		return pkg.Name()
	}
	for _, file := range files {
		path := filepath.ToSlash(fset.File(file.Pos()).Name())
		if _, ok := filesByPath[path]; !ok {
			continue
		}
		append := func(name *ast.Ident, kind, receiver string, end token.Pos, node ast.Node) {
			if name == nil {
				return
			}
			object := info.Defs[name]
			if object == nil {
				symbols = append(symbols, irSymbol{
					ID:         symbolID(path, declaration{Name: name.Name, Kind: kind, Receiver: receiver, StartByte: fset.File(name.Pos()).Offset(name.Pos()), EndByte: fset.File(name.Pos()).Offset(end)}),
					SourcePath: path, Kind: kind, Name: name.Name, Receiver: receiver,
					Exported: ast.IsExported(name.Name), StartByte: fset.File(name.Pos()).Offset(name.Pos()),
					EndByte: fset.File(name.Pos()).Offset(end), Status: "blocked", Reason: "go_types_did_not_resolve_symbol",
				})
				return
			}
			entry := irSymbol{
				ID:         symbolID(path, declaration{Name: name.Name, Kind: kind, Receiver: receiver, StartByte: fset.File(name.Pos()).Offset(name.Pos()), EndByte: fset.File(name.Pos()).Offset(end)}),
				SourcePath: path, Kind: kind, Name: name.Name, Receiver: receiver,
				Exported: ast.IsExported(name.Name), StartByte: fset.File(name.Pos()).Offset(name.Pos()),
				EndByte: fset.File(name.Pos()).Offset(end), Status: "manual",
				Reason: "no deterministic rewrite rule matched",
				GoType: types.TypeString(object.Type(), qualifier),
			}
			if constantValue, ok := object.(*types.Const); ok {
				entry.ConstantValue = constantValue.Val().ExactString()
			}
			if fn, ok := node.(*ast.FuncDecl); ok {
				if candidate := adultPredicateCandidate(file, fn, object, info); candidate != nil {
					entry.Status = "rewrite_candidate"
					entry.Reason = ""
					entry.RewriteCandidate = candidate
				} else if candidate := boolPredicateCandidate(file, fn, object, info); candidate != nil {
					entry.Status = "rewrite_candidate"
					entry.Reason = ""
					entry.RewriteCandidate = candidate
				} else if candidate := boolConstantCandidate(file, fn, object, info); candidate != nil {
					entry.Status = "rewrite_candidate"
					entry.Reason = ""
					entry.RewriteCandidate = candidate
				} else if candidate := int64IdentityCandidate(file, fn, object, info); candidate != nil {
					entry.Status = "rewrite_candidate"
					entry.Reason = ""
					entry.RewriteCandidate = candidate
				} else if candidate := int64ConstantCandidate(file, fn, object, info); candidate != nil {
					entry.Status = "rewrite_candidate"
					entry.Reason = ""
					entry.RewriteCandidate = candidate
				} else if candidate := int64ComparisonCandidate(file, fn, object, info); candidate != nil {
					entry.Status = "rewrite_candidate"
					entry.Reason = ""
					entry.RewriteCandidate = candidate
				} else if candidate := int64SentinelErrorCandidate(file, fn, object, info, sentinels); candidate != nil {
					entry.Status = "rewrite_candidate"
					entry.Reason = ""
					entry.RewriteCandidate = candidate
				}
			}
			symbols = append(symbols, entry)
		}
		for _, declarationNode := range file.Decls {
			switch node := declarationNode.(type) {
			case *ast.FuncDecl:
				receiver := receiverSource(node.Recv, fset)
				append(node.Name, "function", receiver, node.End(), node)
			case *ast.GenDecl:
				kind := strings.ToLower(node.Tok.String())
				for _, spec := range node.Specs {
					switch item := spec.(type) {
					case *ast.TypeSpec:
						append(item.Name, "type", "", item.End(), nil)
					case *ast.ValueSpec:
						for _, name := range item.Names {
							append(name, kind, "", item.End(), nil)
						}
					}
				}
			}
		}
	}
	sort.Slice(symbols, func(i, j int) bool {
		if symbols[i].SourcePath == symbols[j].SourcePath {
			return symbols[i].StartByte < symbols[j].StartByte
		}
		return symbols[i].SourcePath < symbols[j].SourcePath
	})
	return symbols
}

func adultPredicateCandidate(file *ast.File, fn *ast.FuncDecl, object types.Object, info *types.Info) *rewriteCandidate {
	if fn.Recv != nil || fn.Type.TypeParams != nil || fn.Body == nil || fn.Doc != nil || len(fn.Body.List) != 1 {
		return nil
	}
	for _, group := range file.Comments {
		if group.Pos() >= fn.Pos() && group.End() <= fn.End() {
			return nil
		}
	}
	signature, ok := object.Type().(*types.Signature)
	if !ok || signature.Params().Len() != 1 || signature.Results().Len() != 1 || signature.Variadic() ||
		!types.Identical(signature.Params().At(0).Type(), types.Typ[types.Int64]) ||
		!types.Identical(signature.Results().At(0).Type(), types.Typ[types.Bool]) {
		return nil
	}
	parameter := signature.Params().At(0).Name()
	if parameter == "" || parameter == "_" || !isASCIIGoIdentifier(parameter) {
		return nil
	}
	returned, ok := fn.Body.List[0].(*ast.ReturnStmt)
	if !ok || len(returned.Results) != 1 {
		return nil
	}
	comparison, ok := returned.Results[0].(*ast.BinaryExpr)
	if !ok || !(comparison.Op == token.GTR || comparison.Op == token.GEQ || comparison.Op == token.LSS || comparison.Op == token.LEQ || comparison.Op == token.EQL || comparison.Op == token.NEQ) {
		return nil
	}
	identifier, ok := comparison.X.(*ast.Ident)
	if !ok || identifier.Name != parameter || !types.Identical(info.TypeOf(identifier), types.Typ[types.Int64]) {
		return nil
	}
	literal, ok := comparison.Y.(*ast.BasicLit)
	if !ok || literal.Kind != token.INT || !isDecimalIntegerLiteral(literal.Value) {
		return nil
	}
	constantValue := constant.MakeFromLiteral(literal.Value, token.INT, 0)
	if constantValue.Kind() != constant.Int {
		return nil
	}
	value, exact := constant.Int64Val(constantValue)
	if !exact {
		return nil
	}
	targetName, ok := goNameToSnakeCase(fn.Name.Name)
	if !ok || targetName == "main" || scattoKeyword(targetName) {
		return nil
	}
	visibility := ""
	if ast.IsExported(fn.Name.Name) {
		visibility = "pub "
	}
	target := fmt.Sprintf("%sfn %s(%s: Int) -> Bool {\n    return %s %s %d\n}", visibility, targetName, parameter, parameter, comparison.Op, value)
	return &rewriteCandidate{RuleID: "GO-008", TargetName: targetName, TargetSource: target}
}

func isDecimalIntegerLiteral(value string) bool {
	if value == "" || len(value) > 1 && value[0] == '0' {
		return false
	}
	return !strings.HasPrefix(value, "0x") && !strings.HasPrefix(value, "0X") &&
		!strings.HasPrefix(value, "0b") && !strings.HasPrefix(value, "0B") &&
		!strings.HasPrefix(value, "0o") && !strings.HasPrefix(value, "0O")
}

func boolPredicateCandidate(file *ast.File, fn *ast.FuncDecl, object types.Object, info *types.Info) *rewriteCandidate {
	if fn.Recv != nil || fn.Type.TypeParams != nil || fn.Body == nil || fn.Doc != nil || len(fn.Body.List) != 1 {
		return nil
	}
	for _, comments := range file.Comments {
		if comments.Pos() >= fn.Pos() && comments.End() <= fn.End() {
			return nil
		}
	}
	signature, ok := object.Type().(*types.Signature)
	if !ok || signature.Variadic() || signature.Results().Len() != 1 ||
		(signature.Params().Len() < 1 || signature.Params().Len() > 4) ||
		!types.Identical(signature.Results().At(0).Type(), types.Typ[types.Bool]) {
		return nil
	}
	parameters := make([]string, signature.Params().Len())
	for index := range parameters {
		parameter := signature.Params().At(index)
		if !types.Identical(parameter.Type(), types.Typ[types.Bool]) ||
			parameter.Name() == "" || parameter.Name() == "_" || !isASCIIGoIdentifier(parameter.Name()) {
			return nil
		}
		parameters[index] = parameter.Name()
	}
	returned, ok := fn.Body.List[0].(*ast.ReturnStmt)
	if !ok || len(returned.Results) != 1 {
		return nil
	}
	expression, ok := boolPredicateExpression(returned.Results[0], parameters, info)
	if !ok {
		return nil
	}
	targetName, ok := goNameToSnakeCase(fn.Name.Name)
	if !ok || targetName == "main" || scattoKeyword(targetName) {
		return nil
	}
	visibility := ""
	if ast.IsExported(fn.Name.Name) {
		visibility = "pub "
	}
	arguments := make([]string, len(parameters))
	for index, parameter := range parameters {
		arguments[index] = parameter + ": Bool"
	}
	target := fmt.Sprintf("%sfn %s(%s) -> Bool {\n    return %s\n}", visibility, targetName, strings.Join(arguments, ", "), expression)
	return &rewriteCandidate{RuleID: "GO-009", TargetName: targetName, TargetSource: target}
}

func boolPredicateExpression(expression ast.Expr, parameters []string, info *types.Info) (string, bool) {
	parameterSet := make(map[string]bool, len(parameters))
	for _, parameter := range parameters {
		parameterSet[parameter] = true
	}
	return renderBoolPredicateExpression(expression, parameterSet, info, 0)
}

func boolConstantCandidate(file *ast.File, fn *ast.FuncDecl, object types.Object, info *types.Info) *rewriteCandidate {
	if fn.Recv != nil || fn.Type.TypeParams != nil || fn.Body == nil || fn.Doc != nil || len(fn.Body.List) != 1 ||
		fn.Type.Params != nil && len(fn.Type.Params.List) != 0 {
		return nil
	}
	for _, comments := range file.Comments {
		if comments.Pos() >= fn.Pos() && comments.End() <= fn.End() {
			return nil
		}
	}
	signature, ok := object.Type().(*types.Signature)
	if !ok || signature.Variadic() || signature.Params().Len() != 0 || signature.Results().Len() != 1 ||
		!types.Identical(signature.Results().At(0).Type(), types.Typ[types.Bool]) ||
		len(fn.Type.Results.List) != 1 {
		return nil
	}
	resultType, ok := fn.Type.Results.List[0].Type.(*ast.Ident)
	if !ok || resultType.Name != "bool" {
		return nil
	}
	returned, ok := fn.Body.List[0].(*ast.ReturnStmt)
	if !ok || len(returned.Results) != 1 {
		return nil
	}
	value, ok := returned.Results[0].(*ast.Ident)
	if !ok || (value.Name != "true" && value.Name != "false") {
		return nil
	}
	constant := types.Universe.Lookup(value.Name)
	if info.Uses[value] != constant || !types.Identical(info.TypeOf(value), types.Typ[types.Bool]) {
		return nil
	}
	targetName, ok := goNameToSnakeCase(fn.Name.Name)
	if !ok || targetName == "main" || targetName == "true" || targetName == "false" || scattoKeyword(targetName) {
		return nil
	}
	visibility := ""
	if ast.IsExported(fn.Name.Name) {
		visibility = "pub "
	}
	target := fmt.Sprintf("%sfn %s() -> Bool {\n    return %s\n}", visibility, targetName, value.Name)
	return &rewriteCandidate{RuleID: "GO-011", TargetName: targetName, TargetSource: target}
}

func int64IdentityCandidate(file *ast.File, fn *ast.FuncDecl, object types.Object, info *types.Info) *rewriteCandidate {
	if fn.Recv != nil || fn.Type.TypeParams != nil || fn.Body == nil || fn.Doc != nil || len(fn.Body.List) != 1 ||
		fn.Type.Params == nil || len(fn.Type.Params.List) != 1 || len(fn.Type.Params.List[0].Names) != 1 {
		return nil
	}
	for _, comments := range file.Comments {
		if comments.Pos() >= fn.Pos() && comments.End() <= fn.End() {
			return nil
		}
	}
	parameterName := fn.Type.Params.List[0].Names[0]
	parameterType, ok := fn.Type.Params.List[0].Type.(*ast.Ident)
	if !ok || parameterType.Name != "int64" || parameterName.Name == "_" || !isASCIIGoIdentifier(parameterName.Name) {
		return nil
	}
	if fn.Type.Results == nil || len(fn.Type.Results.List) != 1 || len(fn.Type.Results.List[0].Names) != 0 {
		return nil
	}
	resultType, ok := fn.Type.Results.List[0].Type.(*ast.Ident)
	if !ok || resultType.Name != "int64" {
		return nil
	}
	signature, ok := object.Type().(*types.Signature)
	if !ok || signature.Variadic() || signature.Params().Len() != 1 || signature.Results().Len() != 1 ||
		!types.Identical(signature.Params().At(0).Type(), types.Typ[types.Int64]) ||
		!types.Identical(signature.Results().At(0).Type(), types.Typ[types.Int64]) ||
		signature.Params().At(0).Name() != parameterName.Name {
		return nil
	}
	returned, ok := fn.Body.List[0].(*ast.ReturnStmt)
	if !ok || len(returned.Results) != 1 {
		return nil
	}
	returnedName, ok := returned.Results[0].(*ast.Ident)
	if !ok || returnedName.Name != parameterName.Name || info.Uses[returnedName] != signature.Params().At(0) {
		return nil
	}
	targetName, ok := goNameToSnakeCase(fn.Name.Name)
	if !ok || targetName == "main" || scattoKeyword(targetName) {
		return nil
	}
	visibility := ""
	if ast.IsExported(fn.Name.Name) {
		visibility = "pub "
	}
	target := fmt.Sprintf("%sfn %s(%s: Int) -> Int {\n    return %s\n}", visibility, targetName, parameterName.Name, parameterName.Name)
	return &rewriteCandidate{RuleID: "GO-012", TargetName: targetName, TargetSource: target}
}

func int64ConstantCandidate(file *ast.File, fn *ast.FuncDecl, object types.Object, info *types.Info) *rewriteCandidate {
	if fn.Recv != nil || fn.Type.TypeParams != nil || fn.Body == nil || fn.Doc != nil ||
		len(fn.Body.List) != 1 || fn.Type.Params != nil && len(fn.Type.Params.List) != 0 ||
		fn.Type.Results == nil || len(fn.Type.Results.List) != 1 || len(fn.Type.Results.List[0].Names) != 0 {
		return nil
	}
	for _, comments := range file.Comments {
		if comments.Pos() >= fn.Pos() && comments.End() <= fn.End() {
			return nil
		}
	}
	resultType, ok := fn.Type.Results.List[0].Type.(*ast.Ident)
	if !ok || resultType.Name != "int64" {
		return nil
	}
	signature, ok := object.Type().(*types.Signature)
	if !ok || signature.Variadic() || signature.Params().Len() != 0 || signature.Results().Len() != 1 ||
		!types.Identical(signature.Results().At(0).Type(), types.Typ[types.Int64]) {
		return nil
	}
	returned, ok := fn.Body.List[0].(*ast.ReturnStmt)
	if !ok || len(returned.Results) != 1 || !decimalInt64Literal(returned.Results[0]) {
		return nil
	}
	value, ok := info.Types[returned.Results[0]]
	if !ok || value.Value == nil || value.Value.Kind() != constant.Int {
		return nil
	}
	constantValue, exact := constant.Int64Val(value.Value)
	if !exact {
		return nil
	}
	targetName, ok := goNameToSnakeCase(fn.Name.Name)
	if !ok || targetName == "main" || scattoKeyword(targetName) {
		return nil
	}
	visibility := ""
	if ast.IsExported(fn.Name.Name) {
		visibility = "pub "
	}
	target := fmt.Sprintf("%sfn %s() -> Int {\n    return %d\n}", visibility, targetName, constantValue)
	return &rewriteCandidate{RuleID: "GO-013", TargetName: targetName, TargetSource: target}
}

func decimalInt64Literal(expression ast.Expr) bool {
	switch node := expression.(type) {
	case *ast.BasicLit:
		return node.Kind == token.INT && isDecimalIntegerLiteral(node.Value)
	case *ast.UnaryExpr:
		literal, ok := node.X.(*ast.BasicLit)
		return node.Op == token.SUB && ok && literal.Kind == token.INT && isDecimalIntegerLiteral(literal.Value)
	default:
		return false
	}
}

func renderBoolPredicateExpression(expression ast.Expr, parameters map[string]bool, info *types.Info, depth int) (string, bool) {
	if depth > maxBoolPredicateDepth || !types.Identical(info.TypeOf(expression), types.Typ[types.Bool]) {
		return "", false
	}
	switch node := expression.(type) {
	case *ast.Ident:
		if parameters[node.Name] {
			return node.Name, true
		}
	case *ast.ParenExpr:
		return renderBoolPredicateExpression(node.X, parameters, info, depth+1)
	case *ast.UnaryExpr:
		if node.Op == token.NOT {
			operand, ok := renderBoolPredicateExpression(node.X, parameters, info, depth+1)
			if ok {
				return "!" + operand, true
			}
		}
	case *ast.BinaryExpr:
		if node.Op == token.LAND || node.Op == token.LOR || node.Op == token.EQL || node.Op == token.NEQ {
			left, leftOK := renderBoolPredicateExpression(node.X, parameters, info, depth+1)
			right, rightOK := renderBoolPredicateExpression(node.Y, parameters, info, depth+1)
			if leftOK && rightOK {
				return "(" + left + " " + node.Op.String() + " " + right + ")", true
			}
		}
	}
	return "", false
}

func int64ComparisonCandidate(file *ast.File, fn *ast.FuncDecl, object types.Object, info *types.Info) *rewriteCandidate {
	if fn.Recv != nil || fn.Type.TypeParams != nil || fn.Body == nil || fn.Doc != nil || len(fn.Body.List) != 1 ||
		fn.Type.Params == nil {
		return nil
	}
	for _, comments := range file.Comments {
		if comments.Pos() >= fn.Pos() && comments.End() <= fn.End() {
			return nil
		}
	}
	signature, ok := object.Type().(*types.Signature)
	if !ok || signature.Variadic() || signature.Params().Len() != 2 || signature.Results().Len() != 1 ||
		!types.Identical(signature.Results().At(0).Type(), types.Typ[types.Bool]) || len(fn.Type.Results.List) != 1 {
		return nil
	}
	resultType, ok := fn.Type.Results.List[0].Type.(*ast.Ident)
	if !ok || resultType.Name != "bool" {
		return nil
	}
	parameters := make([]*types.Var, 0, 2)
	for _, field := range fn.Type.Params.List {
		if len(field.Names) == 0 {
			return nil
		}
		builtin, ok := field.Type.(*ast.Ident)
		if !ok || builtin.Name != "int64" {
			return nil
		}
		for _, name := range field.Names {
			index := len(parameters)
			if index >= 2 {
				return nil
			}
			parameter := signature.Params().At(index)
			if name.Name == "_" || parameter.Name() != name.Name || !isASCIIGoIdentifier(parameter.Name()) ||
				!types.Identical(parameter.Type(), types.Typ[types.Int64]) {
				return nil
			}
			parameters = append(parameters, parameter)
		}
	}
	if len(parameters) != 2 {
		return nil
	}
	returned, ok := fn.Body.List[0].(*ast.ReturnStmt)
	if !ok || len(returned.Results) != 1 {
		return nil
	}
	comparison, ok := returned.Results[0].(*ast.BinaryExpr)
	if !ok || !(comparison.Op == token.GTR || comparison.Op == token.GEQ || comparison.Op == token.LSS || comparison.Op == token.LEQ || comparison.Op == token.EQL || comparison.Op == token.NEQ) {
		return nil
	}
	left, leftOK := comparison.X.(*ast.Ident)
	right, rightOK := comparison.Y.(*ast.Ident)
	if !leftOK || !rightOK {
		return nil
	}
	leftObject, rightObject := info.Uses[left], info.Uses[right]
	if !((leftObject == parameters[0] && rightObject == parameters[1]) ||
		(leftObject == parameters[1] && rightObject == parameters[0])) {
		return nil
	}
	targetName, ok := goNameToSnakeCase(fn.Name.Name)
	if !ok || targetName == "main" || scattoKeyword(targetName) {
		return nil
	}
	visibility := ""
	if ast.IsExported(fn.Name.Name) {
		visibility = "pub "
	}
	target := fmt.Sprintf("%sfn %s(%s: Int, %s: Int) -> Bool {\n    return %s %s %s\n}",
		visibility, targetName, parameters[0].Name(), parameters[1].Name(), left.Name, comparison.Op, right.Name)
	return &rewriteCandidate{RuleID: "GO-010", TargetName: targetName, TargetSource: target}
}

func int64SentinelErrorCandidate(file *ast.File, fn *ast.FuncDecl, object types.Object, info *types.Info, sentinels map[types.Object]errorSentinel) *rewriteCandidate {
	if fn.Recv != nil || fn.Type.TypeParams != nil || fn.Body == nil || fn.Doc != nil || len(fn.Body.List) != 2 ||
		fn.Type.Params == nil || len(fn.Type.Params.List) != 1 || len(fn.Type.Params.List[0].Names) != 1 ||
		fn.Type.Results == nil || len(fn.Type.Results.List) != 2 ||
		len(fn.Type.Results.List[0].Names) != 0 || len(fn.Type.Results.List[1].Names) != 0 {
		return nil
	}
	for _, comments := range file.Comments {
		if comments.Pos() >= fn.Pos() && comments.End() <= fn.End() {
			return nil
		}
	}
	parameter := fn.Type.Params.List[0].Names[0]
	parameterType, ok := fn.Type.Params.List[0].Type.(*ast.Ident)
	if !ok || parameterType.Name != "int64" || parameter.Name == "_" || !isASCIIGoIdentifier(parameter.Name) {
		return nil
	}
	resultType, ok := fn.Type.Results.List[0].Type.(*ast.Ident)
	if !ok || resultType.Name != "int64" {
		return nil
	}
	errorType, ok := fn.Type.Results.List[1].Type.(*ast.Ident)
	if !ok || errorType.Name != "error" {
		return nil
	}
	signature, ok := object.Type().(*types.Signature)
	if !ok || signature.Variadic() || signature.Params().Len() != 1 || signature.Results().Len() != 2 ||
		!types.Identical(signature.Params().At(0).Type(), types.Typ[types.Int64]) ||
		!types.Identical(signature.Results().At(0).Type(), types.Typ[types.Int64]) ||
		!types.Identical(signature.Results().At(1).Type(), types.Universe.Lookup("error").Type()) {
		return nil
	}
	parameterObject := signature.Params().At(0)
	if info.Defs[parameter] != parameterObject {
		return nil
	}
	guard, ok := fn.Body.List[0].(*ast.IfStmt)
	if !ok || guard.Init != nil || guard.Else != nil || len(guard.Body.List) != 1 {
		return nil
	}
	comparison, ok := guard.Cond.(*ast.BinaryExpr)
	if !ok || !isIntegerComparison(comparison.Op) {
		return nil
	}
	left, ok := comparison.X.(*ast.Ident)
	if !ok || info.Uses[left] != parameterObject || !decimalInt64Literal(comparison.Y) {
		return nil
	}
	constantValue, ok := info.Types[comparison.Y]
	if !ok || constantValue.Value == nil || constantValue.Value.Kind() != constant.Int {
		return nil
	}
	threshold, exact := constant.Int64Val(constantValue.Value)
	if !exact {
		return nil
	}
	errorReturn, ok := guard.Body.List[0].(*ast.ReturnStmt)
	if !ok || len(errorReturn.Results) != 2 || !isZeroInt64Literal(errorReturn.Results[0], info) {
		return nil
	}
	errorIdentifier, ok := errorReturn.Results[1].(*ast.Ident)
	if !ok {
		return nil
	}
	errorObject := info.Uses[errorIdentifier]
	sentinel, ok := sentinels[errorObject]
	if !ok || sentinel.Uses != 1 || sentinel.Written {
		return nil
	}
	finalReturn, ok := fn.Body.List[1].(*ast.ReturnStmt)
	if !ok || len(finalReturn.Results) != 2 {
		return nil
	}
	returnedValue, ok := finalReturn.Results[0].(*ast.Ident)
	if !ok || info.Uses[returnedValue] != parameterObject {
		return nil
	}
	nilValue, ok := finalReturn.Results[1].(*ast.Ident)
	if !ok || !info.Types[nilValue].IsNil() {
		return nil
	}
	targetName, ok := goNameToSnakeCase(fn.Name.Name)
	if !ok || targetName == "main" || scattoKeyword(targetName) {
		return nil
	}
	errorTypeName := scattoErrorTypeName(targetName)
	visibility := ""
	if ast.IsExported(fn.Name.Name) {
		visibility = "pub "
	}
	message, ok := scattoStringLiteral(sentinel.Message)
	if !ok {
		return nil
	}
	target := fmt.Sprintf("%sfn %s(%s: Int) -> Result<Int, %s> {\n    if %s %s %d {\n        return Err(%s.%s(%s))\n    }\n    return Ok(%s)\n}\n\n%senum %s { %s(String), }",
		visibility, targetName, parameter.Name, errorTypeName,
		parameter.Name, comparison.Op, threshold,
		errorTypeName, sentinel.Variant, message, parameter.Name,
		visibility, errorTypeName, sentinel.Variant)
	return &rewriteCandidate{
		RuleID: "GO-002", TargetName: targetName, TargetSource: target,
		ErrorType: errorTypeName, SentinelName: sentinel.Name,
		SentinelTag: sentinel.Variant, SentinelMessage: sentinel.Message,
		ErrorOperator: comparison.Op.String(), ErrorThreshold: &threshold,
	}
}

func isIntegerComparison(operator token.Token) bool {
	return operator == token.LSS || operator == token.LEQ || operator == token.GTR ||
		operator == token.GEQ || operator == token.EQL || operator == token.NEQ
}

func isZeroInt64Literal(expression ast.Expr, info *types.Info) bool {
	literal, ok := expression.(*ast.BasicLit)
	if !ok || literal.Kind != token.INT || literal.Value != "0" {
		return false
	}
	value, ok := info.Types[expression]
	return ok && value.Value != nil && value.Value.Kind() == constant.Int && constant.Sign(value.Value) == 0
}

func scattoErrorTypeName(functionName string) string {
	var result strings.Builder
	for _, part := range strings.Split(functionName, "_") {
		if part == "" {
			continue
		}
		result.WriteString(strings.ToUpper(part[:1]))
		result.WriteString(part[1:])
	}
	result.WriteString("Error")
	return result.String()
}

func scattoVariantName(name string) string {
	if name == "" {
		return ""
	}
	return strings.ToUpper(name[:1]) + name[1:]
}

func scattoStringLiteral(value string) (string, bool) {
	if !utf8.ValidString(value) {
		return "", false
	}
	var result strings.Builder
	result.WriteByte('"')
	for _, character := range value {
		switch character {
		case '"':
			result.WriteString(`\"`)
		case '\\':
			result.WriteString(`\\`)
		case '\n':
			result.WriteString(`\n`)
		case '\r':
			result.WriteString(`\r`)
		case '\t':
			result.WriteString(`\t`)
		default:
			if unicode.IsControl(character) {
				fmt.Fprintf(&result, `\u{%x}`, character)
			} else {
				result.WriteRune(character)
			}
		}
	}
	result.WriteByte('"')
	return result.String(), true
}

func resolveCandidateCollisions(symbols []irSymbol) {
	targetIndexes := make(map[string][]int)
	for index := range symbols {
		targetName := ""
		if symbols[index].RewriteCandidate != nil {
			targetName = symbols[index].RewriteCandidate.TargetName
		} else if mapped, ok := goNameToSnakeCase(symbols[index].Name); ok {
			targetName = mapped
		}
		if targetName != "" {
			targetIndexes[targetName] = append(targetIndexes[targetName], index)
		}
	}
	for _, indexes := range targetIndexes {
		if len(indexes) < 2 {
			continue
		}
		for _, index := range indexes {
			if symbols[index].RewriteCandidate != nil {
				symbols[index].RewriteCandidate = nil
				symbols[index].Status = "manual"
				symbols[index].Reason = "target name collides with another source symbol"
			}
		}
	}
}

func symbolID(path string, value declaration) string {
	identity := value.Name
	if value.Receiver != "" {
		identity = value.Receiver + "." + identity
	}
	return fmt.Sprintf("%s#%s:%s@%d", path, value.Kind, identity, value.StartByte)
}

func receiverSource(receiver *ast.FieldList, fset *token.FileSet) string {
	if receiver == nil || len(receiver.List) == 0 {
		return ""
	}
	var formatted strings.Builder
	if format.Node(&formatted, fset, receiver.List[0].Type) != nil {
		return ""
	}
	return formatted.String()
}

func packageImportPath(directory string, modules []moduleInfo) string {
	module := moduleForDirectory(directory, modules)
	if module == nil {
		return directory
	}
	moduleRoot := filepath.ToSlash(filepath.Dir(filepath.FromSlash(module.Path)))
	relative := directory
	if moduleRoot != "." && moduleRoot != "" {
		relative = strings.TrimPrefix(directory, moduleRoot)
		relative = strings.TrimPrefix(relative, "/")
	}
	if relative == "" || relative == "." {
		return module.ModulePath
	}
	return strings.TrimRight(module.ModulePath, "/") + "/" + relative
}

func packageGoVersion(directory string, modules []moduleInfo) string {
	module := moduleForDirectory(directory, modules)
	if module == nil || module.GoVersion == "" {
		return ""
	}
	parts := strings.Split(module.GoVersion, ".")
	if len(parts) < 2 {
		return ""
	}
	return "go" + parts[0] + "." + parts[1]
}

func moduleForDirectory(directory string, modules []moduleInfo) *moduleInfo {
	var selected *moduleInfo
	selectedDepth := -1
	for index := range modules {
		moduleRoot := filepath.ToSlash(filepath.Dir(filepath.FromSlash(modules[index].Path)))
		if moduleRoot == "." {
			moduleRoot = ""
		}
		if moduleRoot != "" && directory != moduleRoot && !strings.HasPrefix(directory, moduleRoot+"/") {
			continue
		}
		depth := strings.Count(moduleRoot, "/") + 1
		if moduleRoot == "" {
			depth = 0
		}
		if depth > selectedDepth {
			selected = &modules[index]
			selectedDepth = depth
		}
	}
	return selected
}

func isPlatformSpecificGoFile(path string) bool {
	name := strings.TrimSuffix(filepath.Base(path), ".go")
	parts := strings.Split(name, "_")
	if len(parts) < 2 {
		return false
	}
	last := parts[len(parts)-1]
	if knownGOOS(last) || knownGOARCH(last) {
		return true
	}
	return len(parts) >= 3 && knownGOOS(parts[len(parts)-2]) && knownGOARCH(last)
}

func knownGOOS(value string) bool {
	switch value {
	case "aix", "android", "darwin", "dragonfly", "freebsd", "illumos", "ios", "js", "linux", "netbsd", "openbsd", "plan9", "solaris", "wasip1", "windows":
		return true
	default:
		return false
	}
}

func knownGOARCH(value string) bool {
	switch value {
	case "386", "amd64", "amd64p32", "arm", "arm64", "loong64", "mips", "mipsle", "mips64", "mips64le", "ppc64", "ppc64le", "riscv64", "s390x", "sparc64", "wasm":
		return true
	default:
		return false
	}
}

func sortedKeys(values map[string]bool) []string {
	result := make([]string, 0, len(values))
	for value := range values {
		result = append(result, value)
	}
	sort.Strings(result)
	return result
}

func sortedUnique(values []string) []string {
	if len(values) == 0 {
		return []string{}
	}
	sort.Strings(values)
	result := values[:1]
	for _, value := range values[1:] {
		if value != result[len(result)-1] {
			result = append(result, value)
		}
	}
	return result
}

func appendUnique(values []string, value string) []string {
	for _, current := range values {
		if current == value {
			return values
		}
	}
	return append(values, value)
}

func isASCIIGoIdentifier(value string) bool {
	if value == "" {
		return false
	}
	for index, char := range value {
		if !(char == '_' || char >= 'a' && char <= 'z' || char >= 'A' && char <= 'Z' || index > 0 && char >= '0' && char <= '9') {
			return false
		}
	}
	return true
}

func goNameToSnakeCase(value string) (string, bool) {
	if !isASCIIGoIdentifier(value) {
		return "", false
	}
	runes := []rune(value)
	var output strings.Builder
	for index, current := range runes {
		if current >= 'A' && current <= 'Z' {
			previousLower := index > 0 && (runes[index-1] >= 'a' && runes[index-1] <= 'z' || runes[index-1] >= '0' && runes[index-1] <= '9')
			nextLower := index+1 < len(runes) && runes[index+1] >= 'a' && runes[index+1] <= 'z'
			previousUpper := index > 0 && runes[index-1] >= 'A' && runes[index-1] <= 'Z'
			if index > 0 && (previousLower || previousUpper && nextLower) {
				output.WriteByte('_')
			}
			output.WriteRune(current + ('a' - 'A'))
		} else {
			output.WriteRune(current)
		}
	}
	return output.String(), true
}

func scattoKeyword(value string) bool {
	switch value {
	case "async", "await", "effects", "for", "spawn", "extern", "unsafe", "trait", "impl", "class", "null", "throw", "try", "macro", "yield", "switch", "do", "defer", "fn", "pub", "let", "if", "else", "while", "match", "return", "using", "type", "where", "in":
		return true
	default:
		return false
	}
}

func readSourceFile(rootDir *os.Root, root, relativePath string) ([]byte, error) {
	parts := strings.Split(filepath.FromSlash(relativePath), string(filepath.Separator))
	parent := root
	for _, part := range parts[:len(parts)-1] {
		parent = filepath.Join(parent, part)
		info, err := os.Lstat(parent)
		if err != nil {
			return nil, fmt.Errorf("inspect %s: %w", relativePath, err)
		}
		if info.Mode()&fs.ModeSymlink != 0 || !info.IsDir() {
			return nil, fmt.Errorf("refusing symlink or non-directory path component in %s", relativePath)
		}
	}
	path := filepath.Join(root, filepath.FromSlash(relativePath))
	before, err := os.Lstat(path)
	if err != nil {
		return nil, fmt.Errorf("inspect %s: %w", relativePath, err)
	}
	if before.Mode()&fs.ModeSymlink != 0 || !before.Mode().IsRegular() {
		return nil, fmt.Errorf("refusing symlink or non-regular file %s", relativePath)
	}
	if before.Size() > maxFileBytes {
		return nil, fmt.Errorf("%s exceeds the %d-byte file limit", relativePath, maxFileBytes)
	}
	file, err := rootDir.Open(filepath.FromSlash(relativePath))
	if err != nil {
		return nil, fmt.Errorf("open %s within source root: %w", relativePath, err)
	}
	defer file.Close()
	opened, err := file.Stat()
	if err != nil {
		return nil, fmt.Errorf("inspect opened %s: %w", relativePath, err)
	}
	if !opened.Mode().IsRegular() || !os.SameFile(before, opened) {
		return nil, fmt.Errorf("source file changed during inventory: %s", relativePath)
	}
	data, err := io.ReadAll(io.LimitReader(file, maxFileBytes+1))
	if err != nil {
		return nil, fmt.Errorf("read %s: %w", relativePath, err)
	}
	if int64(len(data)) > maxFileBytes {
		return nil, fmt.Errorf("%s exceeds the %d-byte file limit", relativePath, maxFileBytes)
	}
	return data, nil
}

func parseGoFile(fset *token.FileSet, path string, source []byte) (goFile, string) {
	file := goFile{Path: path, Test: strings.HasSuffix(path, "_test.go"), Imports: []importSpec{}, Declarations: []declaration{}}
	file.SHA256 = hashBytes(source)
	file.Generated = strings.Contains(string(source[:min(len(source), 2048)]), "Code generated ") && strings.Contains(string(source[:min(len(source), 2048)]), " DO NOT EDIT.")
	fsetFile, parseErr := parser.ParseFile(fset, path, source, parser.ParseComments|parser.AllErrors)
	if fsetFile == nil {
		if parseErr != nil {
			return file, parseErr.Error()
		}
		return file, "parser returned no syntax tree"
	}
	file.Package = fsetFile.Name.Name
	for _, group := range fsetFile.Comments {
		for _, comment := range group.List {
			text := strings.TrimSpace(strings.TrimPrefix(comment.Text, "//"))
			if strings.HasPrefix(text, "go:build ") || strings.HasPrefix(text, "+build ") {
				file.BuildConstraints = append(file.BuildConstraints, text)
			}
			if strings.HasPrefix(text, "go:generate ") {
				file.GoGenerate = append(file.GoGenerate, text)
			}
		}
	}
	for _, spec := range fsetFile.Imports {
		pathValue, err := strconv.Unquote(spec.Path.Value)
		if err != nil {
			continue
		}
		alias := ""
		if spec.Name != nil {
			alias = spec.Name.Name
		}
		file.Imports = append(file.Imports, importSpec{Path: pathValue, Alias: alias})
		file.HasUnsafe = file.HasUnsafe || pathValue == "unsafe"
		file.UsesCgo = file.UsesCgo || pathValue == "C"
	}
	sort.Slice(file.Imports, func(i, j int) bool {
		if file.Imports[i].Path == file.Imports[j].Path {
			return file.Imports[i].Alias < file.Imports[j].Alias
		}
		return file.Imports[i].Path < file.Imports[j].Path
	})
	if parseErr != nil {
		file.ParseError = parseErr.Error()
		return file, file.ParseError
	}
	for _, declarationNode := range fsetFile.Decls {
		switch node := declarationNode.(type) {
		case *ast.FuncDecl:
			if node.Name != nil {
				receiver := ""
				if node.Recv != nil && len(node.Recv.List) > 0 {
					var formatted strings.Builder
					if format.Node(&formatted, fset, node.Recv.List[0].Type) == nil {
						receiver = formatted.String()
					}
				}
				file.Declarations = append(file.Declarations, declarationFrom(fset, node.Name.Name, "function", receiver, node.Name.Pos(), node.End(), node.Type))
			}
		case *ast.GenDecl:
			kind := strings.ToLower(node.Tok.String())
			for _, spec := range node.Specs {
				switch item := spec.(type) {
				case *ast.TypeSpec:
					file.Declarations = append(file.Declarations, declarationFrom(fset, item.Name.Name, "type", "", item.Name.Pos(), item.End(), item.Type))
				case *ast.ValueSpec:
					for _, name := range item.Names {
						file.Declarations = append(file.Declarations, declarationFrom(fset, name.Name, kind, "", name.Pos(), item.End(), nil))
					}
				}
			}
		}
	}
	sort.Slice(file.Declarations, func(i, j int) bool {
		if file.Declarations[i].StartByte == file.Declarations[j].StartByte {
			return file.Declarations[i].Name < file.Declarations[j].Name
		}
		return file.Declarations[i].StartByte < file.Declarations[j].StartByte
	})
	return file, ""
}

func declarationFrom(fset *token.FileSet, name, kind, receiver string, start, end token.Pos, signature ast.Node) declaration {
	file := fset.File(start)
	if file == nil {
		return declaration{Name: name, Kind: kind, Exported: ast.IsExported(name), Receiver: receiver}
	}
	entry := declaration{Name: name, Kind: kind, Exported: ast.IsExported(name), Receiver: receiver, StartByte: file.Offset(start), EndByte: file.Offset(end)}
	if signature != nil {
		var formatted strings.Builder
		if format.Node(&formatted, fset, signature) == nil {
			entry.Signature = formatted.String()
		}
	}
	return entry
}

func parseModuleHeader(source []byte) (string, string, error) {
	modulePath, goVersion := "", ""
	for _, line := range strings.Split(string(source), "\n") {
		line = strings.TrimSpace(line)
		if line == "" || strings.HasPrefix(line, "//") {
			continue
		}
		fields := strings.Fields(line)
		if len(fields) >= 2 && fields[0] == "module" {
			modulePath = strings.Trim(fields[1], "\"")
			if unquoted, err := strconv.Unquote(fields[1]); err == nil {
				modulePath = unquoted
			} else if strings.HasPrefix(fields[1], "\"") {
				return "", "", fmt.Errorf("invalid quoted module path")
			}
		}
		if len(fields) >= 2 && fields[0] == "go" {
			goVersion = fields[1]
		}
	}
	if modulePath == "" {
		return "", "", fmt.Errorf("missing module directive")
	}
	return modulePath, goVersion, nil
}

func goModToken(value string) (string, error) {
	if strings.HasPrefix(value, "\"") {
		return strconv.Unquote(value)
	}
	if strings.ContainsAny(value, "\\\"'\t ") {
		return "", errors.New("module token is not normalized")
	}
	return value, nil
}

func parseModuleWorkspaceDirectives(source []byte) (map[string]bool, string, bool, bool, error) {
	requires := make(map[string]bool)
	toolchain := ""
	hasReplace, hasExclude := false, false
	inRequireBlock := false
	seenGo := false
	for lineIndex, rawLine := range strings.Split(string(source), "\n") {
		line, err := stripWorkspaceComment(strings.TrimSpace(rawLine))
		if err != nil {
			return nil, "", false, false, fmt.Errorf("line %d: %w", lineIndex+1, err)
		}
		line = strings.TrimSpace(line)
		if line == "" {
			continue
		}
		if inRequireBlock {
			if line == ")" {
				inRequireBlock = false
				continue
			}
			fields := strings.Fields(line)
			if len(fields) != 2 {
				return nil, "", false, false, fmt.Errorf("line %d: malformed require entry", lineIndex+1)
			}
			modulePath, err := goModToken(fields[0])
			if err != nil || modulePath == "" || requires[modulePath] {
				return nil, "", false, false, fmt.Errorf("line %d: invalid required module path", lineIndex+1)
			}
			requires[modulePath] = true
			continue
		}
		fields := strings.Fields(line)
		if len(fields) == 0 {
			continue
		}
		switch fields[0] {
		case "go":
			if seenGo || len(fields) != 2 {
				return nil, "", false, false, fmt.Errorf("line %d: malformed or duplicate go directive", lineIndex+1)
			}
			if _, ok := parseGoRelease(fields[1]); !ok {
				return nil, "", false, false, fmt.Errorf("line %d: invalid go version", lineIndex+1)
			}
			seenGo = true
		case "require":
			if len(fields) == 2 && fields[1] == "(" {
				inRequireBlock = true
				continue
			}
			if len(fields) != 3 {
				return nil, "", false, false, fmt.Errorf("line %d: malformed require directive", lineIndex+1)
			}
			modulePath, err := goModToken(fields[1])
			if err != nil || modulePath == "" || requires[modulePath] {
				return nil, "", false, false, fmt.Errorf("line %d: invalid required module path", lineIndex+1)
			}
			requires[modulePath] = true
		case "replace":
			hasReplace = true
		case "exclude":
			hasExclude = true
		case "toolchain":
			if toolchain != "" || len(fields) != 2 || !strings.HasPrefix(fields[1], "go") {
				return nil, "", false, false, fmt.Errorf("line %d: malformed or duplicate toolchain directive", lineIndex+1)
			}
			if _, ok := parseGoRelease(strings.TrimPrefix(fields[1], "go")); !ok {
				return nil, "", false, false, fmt.Errorf("line %d: invalid toolchain version", lineIndex+1)
			}
			toolchain = fields[1]
		}
	}
	if inRequireBlock {
		return nil, "", false, false, errors.New("unterminated require block")
	}
	return requires, toolchain, hasReplace, hasExclude, nil
}

func parseWorkspaceFile(source []byte) (workspaceInfo, error) {
	if int64(len(source)) > maxWorkspaceBytes {
		return workspaceInfo{}, fmt.Errorf("workspace file exceeds the %d-byte limit", maxWorkspaceBytes)
	}
	var result workspaceInfo
	seenGo, seenToolchain := false, false
	inUseBlock := false
	for lineIndex, rawLine := range strings.Split(string(source), "\n") {
		line, err := stripWorkspaceComment(strings.TrimSpace(rawLine))
		if err != nil {
			return workspaceInfo{}, fmt.Errorf("line %d: %w", lineIndex+1, err)
		}
		line = strings.TrimSpace(line)
		if line == "" {
			continue
		}
		if inUseBlock {
			if line == ")" {
				inUseBlock = false
				continue
			}
			if strings.ContainsAny(line, "()") {
				return workspaceInfo{}, fmt.Errorf("line %d: malformed use block", lineIndex+1)
			}
			useDir, err := parseWorkspaceUsePath(line)
			if err != nil {
				return workspaceInfo{}, fmt.Errorf("line %d: %w", lineIndex+1, err)
			}
			result.UseDirs = append(result.UseDirs, useDir)
			continue
		}
		if line == ")" {
			return workspaceInfo{}, fmt.Errorf("line %d: unexpected closing parenthesis", lineIndex+1)
		}
		fields := strings.Fields(line)
		if len(fields) == 2 && fields[0] == "use" && fields[1] == "(" {
			inUseBlock = true
			continue
		}
		if len(fields) == 0 {
			continue
		}
		switch fields[0] {
		case "go":
			if seenGo || len(fields) != 2 {
				return workspaceInfo{}, fmt.Errorf("line %d: malformed or duplicate go directive", lineIndex+1)
			}
			if _, ok := parseGoRelease(fields[1]); !ok {
				return workspaceInfo{}, fmt.Errorf("line %d: invalid go version", lineIndex+1)
			}
			result.GoVersion, seenGo = fields[1], true
		case "toolchain":
			if seenToolchain || len(fields) != 2 || !strings.HasPrefix(fields[1], "go") {
				return workspaceInfo{}, fmt.Errorf("line %d: malformed or duplicate toolchain directive", lineIndex+1)
			}
			if _, ok := parseGoRelease(strings.TrimPrefix(fields[1], "go")); !ok {
				return workspaceInfo{}, fmt.Errorf("line %d: invalid toolchain version", lineIndex+1)
			}
			result.Toolchain, seenToolchain = fields[1], true
		case "use":
			argument := strings.TrimSpace(strings.TrimPrefix(line, "use"))
			if argument == "" {
				return workspaceInfo{}, fmt.Errorf("line %d: use requires a module directory", lineIndex+1)
			}
			useDir, err := parseWorkspaceUsePath(argument)
			if err != nil {
				return workspaceInfo{}, fmt.Errorf("line %d: %w", lineIndex+1, err)
			}
			result.UseDirs = append(result.UseDirs, useDir)
		default:
			return workspaceInfo{}, fmt.Errorf("line %d: unsupported workspace directive %q", lineIndex+1, fields[0])
		}
	}
	if inUseBlock {
		return workspaceInfo{}, errors.New("unterminated use block")
	}
	if len(result.UseDirs) == 0 {
		return workspaceInfo{}, errors.New("workspace must select at least one local module with use")
	}
	if result.GoVersion != "" {
		workspaceVersion, _ := parseGoRelease(result.GoVersion)
		toolVersion, ok := parseGoRelease(strings.TrimPrefix(runtime.Version(), "go"))
		if !ok || compareGoRelease(workspaceVersion, toolVersion) > 0 {
			return workspaceInfo{}, fmt.Errorf("workspace go version %s exceeds selected Go toolchain %s", result.GoVersion, runtime.Version())
		}
	}
	if result.Toolchain != "" && result.Toolchain != runtime.Version() {
		return workspaceInfo{}, fmt.Errorf("workspace toolchain %s does not match selected local Go toolchain %s", result.Toolchain, runtime.Version())
	}
	return result, nil
}

func stripWorkspaceComment(line string) (string, error) {
	inQuote, escaped := false, false
	for index := 0; index < len(line); index++ {
		byte := line[index]
		if inQuote {
			if escaped {
				escaped = false
				continue
			}
			if byte == '\\' {
				escaped = true
			} else if byte == '"' {
				inQuote = false
			}
			continue
		}
		if byte == '"' {
			inQuote = true
			continue
		}
		if byte == '/' && index+1 < len(line) && line[index+1] == '/' {
			return strings.TrimSpace(line[:index]), nil
		}
	}
	if inQuote || escaped {
		return "", errors.New("unterminated quoted string")
	}
	return line, nil
}

func parseWorkspaceUsePath(argument string) (string, error) {
	value := strings.TrimSpace(argument)
	if strings.HasPrefix(value, "\"") {
		unquoted, err := strconv.Unquote(value)
		if err != nil {
			return "", errors.New("invalid quoted use path")
		}
		value = unquoted
	} else if strings.ContainsAny(value, "\\\"'\t ") {
		return "", errors.New("use path with whitespace must be quoted; backslashes are not accepted")
	}
	if value == "" || strings.Contains(value, "\\") || filepath.IsAbs(filepath.FromSlash(value)) {
		return "", errors.New("use path must be a nonempty relative path")
	}
	clean := filepath.ToSlash(filepath.Clean(filepath.FromSlash(value)))
	comparison := strings.TrimPrefix(value, "./")
	if clean != comparison && !(clean == "." && value == ".") {
		return "", errors.New("use path must be normalized")
	}
	if clean == ".." || strings.HasPrefix(clean, "../") {
		return "", errors.New("use path escapes the workspace root")
	}
	return clean, nil
}

func parseGoRelease(value string) ([3]int, bool) {
	var release [3]int
	parts := strings.Split(value, ".")
	if len(parts) < 2 || len(parts) > 3 {
		return release, false
	}
	for index, part := range parts {
		if part == "" {
			return release, false
		}
		for _, digit := range part {
			if digit < '0' || digit > '9' {
				return release, false
			}
		}
		number, err := strconv.Atoi(part)
		if err != nil || number < 0 {
			return release, false
		}
		release[index] = number
	}
	return release, true
}

func compareGoRelease(left, right [3]int) int {
	for index := range left {
		if left[index] < right[index] {
			return -1
		}
		if left[index] > right[index] {
			return 1
		}
	}
	return 0
}

func selectWorkspaceModules(root string, workspace workspaceInfo, modules []moduleInfo) (map[string]bool, error) {
	selected := make(map[string]bool, len(workspace.UseDirs))
	modulePaths := make(map[string]string, len(workspace.UseDirs))
	selectedDirectories := make([]string, 0, len(workspace.UseDirs))
	toolVersion, toolVersionOK := parseGoRelease(strings.TrimPrefix(runtime.Version(), "go"))
	if !toolVersionOK {
		return nil, fmt.Errorf("cannot identify selected Go toolchain %s", runtime.Version())
	}
	var workspaceVersion [3]int
	if workspace.GoVersion != "" {
		workspaceVersion, _ = parseGoRelease(workspace.GoVersion)
	}
	for _, useDir := range workspace.UseDirs {
		absolute := filepath.Join(root, filepath.FromSlash(useDir))
		if err := validateWorkspaceDirectory(root, absolute); err != nil {
			return nil, fmt.Errorf("use path %q: %w", useDir, err)
		}
		moduleFile := filepath.ToSlash(filepath.Join(filepath.FromSlash(useDir), "go.mod"))
		if useDir == "." {
			moduleFile = "go.mod"
		}
		var found *moduleInfo
		for index := range modules {
			if modules[index].Path == moduleFile {
				if found != nil {
					return nil, fmt.Errorf("use path %q matches multiple go.mod files", useDir)
				}
				found = &modules[index]
			}
		}
		if found == nil {
			return nil, fmt.Errorf("use path %q has no inventoried go.mod", useDir)
		}
		if found.MetadataError != "" {
			return nil, fmt.Errorf("selected module %q metadata is malformed: %s", found.ModulePath, found.MetadataError)
		}
		if found.GoVersion != "" {
			moduleVersion, ok := parseGoRelease(found.GoVersion)
			if !ok || compareGoRelease(moduleVersion, toolVersion) > 0 {
				return nil, fmt.Errorf("module %q requires go %s beyond selected local toolchain %s", found.ModulePath, found.GoVersion, runtime.Version())
			}
			if workspace.GoVersion != "" && compareGoRelease(moduleVersion, workspaceVersion) > 0 {
				return nil, fmt.Errorf("workspace go version %s is lower than module %q requirement %s", workspace.GoVersion, found.ModulePath, found.GoVersion)
			}
		}
		if found.HasReplace || found.HasExclude {
			return nil, fmt.Errorf("module %q uses replace or exclude directives, which are outside the local workspace subset", found.ModulePath)
		}
		if found.Toolchain != "" && found.Toolchain != runtime.Version() {
			return nil, fmt.Errorf("module %q toolchain %s does not match selected local Go toolchain %s", found.ModulePath, found.Toolchain, runtime.Version())
		}
		if selected[found.Path] {
			return nil, fmt.Errorf("use path %q is selected more than once", useDir)
		}
		if prior, exists := modulePaths[found.ModulePath]; exists {
			return nil, fmt.Errorf("module path %q is selected by both %q and %q", found.ModulePath, prior, useDir)
		}
		for _, priorDirectory := range selectedDirectories {
			priorAbsolute := filepath.Join(root, filepath.FromSlash(priorDirectory))
			if within(priorAbsolute, absolute) || within(absolute, priorAbsolute) {
				return nil, fmt.Errorf("nested workspace modules %q and %q are ambiguous", priorDirectory, useDir)
			}
		}
		selected[found.Path] = true
		modulePaths[found.ModulePath] = useDir
		selectedDirectories = append(selectedDirectories, useDir)
	}
	return selected, nil
}

func validateWorkspaceDirectory(root, directory string) error {
	canonicalRoot, err := filepath.EvalSymlinks(root)
	if err != nil {
		return errors.New("workspace root cannot be resolved")
	}
	if !within(root, directory) {
		return errors.New("directory escapes the workspace root")
	}
	relative, err := filepath.Rel(root, directory)
	if err != nil {
		return errors.New("cannot normalize directory path")
	}
	current := root
	if relative != "." {
		for _, component := range strings.Split(relative, string(filepath.Separator)) {
			if component == "" || component == "." || component == ".." {
				return errors.New("directory path is not normalized")
			}
			current = filepath.Join(current, component)
			info, err := os.Lstat(current)
			if err != nil {
				return errors.New("directory does not exist")
			}
			if info.Mode()&os.ModeSymlink != 0 {
				return errors.New("symlink path components are not accepted")
			}
			if !info.IsDir() {
				return errors.New("path component is not a directory")
			}
		}
	}
	canonicalDirectory, err := filepath.EvalSymlinks(directory)
	if err != nil || !within(canonicalRoot, canonicalDirectory) {
		return errors.New("directory cannot be resolved inside the workspace root")
	}
	return nil
}

func prepareOutputPath(value string) (string, string, error) {
	absolute, err := filepath.Abs(value)
	if err != nil {
		return "", "", fmt.Errorf("resolve output path: %w", err)
	}
	parent := filepath.Dir(absolute)
	parent, err = filepath.EvalSymlinks(parent)
	if err != nil {
		return "", "", fmt.Errorf("output parent must exist: %w", err)
	}
	return filepath.Join(parent, filepath.Base(absolute)), parent, nil
}

func pathsOverlap(a, b string) bool { return within(a, b) || within(b, a) }

func within(parent, child string) bool {
	rel, err := filepath.Rel(parent, child)
	return err == nil && (rel == "." || (rel != ".." && !strings.HasPrefix(rel, ".."+string(filepath.Separator))))
}

func excludedDirectory(name string) bool {
	switch name {
	case ".git", ".hg", ".svn", "vendor", "node_modules", "build", "dist", "target", "coverage":
		return true
	default:
		return false
	}
}

func isInterestingFile(name, ext string) bool {
	return ext == ".go" || ext == ".s" || ext == ".c" || ext == ".h" || ext == ".syso" || name == "go.mod" || name == "go.work" || name == "go.sum" || name == "go.work.sum" || isLicenseName(name)
}

func isLicenseName(name string) bool {
	upper := strings.ToUpper(name)
	return strings.HasPrefix(upper, "LICENSE") || strings.HasPrefix(upper, "COPYING") || strings.HasPrefix(upper, "NOTICE")
}

func hashBytes(data []byte) string { sum := sha256.Sum256(data); return hex.EncodeToString(sum[:]) }

func writeJSON(path string, value any) error {
	data, err := json.MarshalIndent(value, "", "  ")
	if err != nil {
		return fmt.Errorf("encode %s: %w", filepath.Base(path), err)
	}
	data = append(data, '\n')
	if err := os.WriteFile(path, data, 0o600); err != nil {
		return fmt.Errorf("write %s: %w", filepath.Base(path), err)
	}
	return nil
}
