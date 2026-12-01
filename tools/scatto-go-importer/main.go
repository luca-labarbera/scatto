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
	"go/format"
	"go/parser"
	"go/token"
	"io"
	"io/fs"
	"os"
	"path/filepath"
	"sort"
	"strconv"
	"strings"
)

const (
	importerVersion = "0.1.0"
	maxSourceFiles  = 50_000
	maxSourceBytes  = int64(512 << 20)
	maxFileBytes    = int64(16 << 20)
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
	Path       string `json:"path"`
	ModulePath string `json:"module_path,omitempty"`
	GoVersion  string `json:"go_version,omitempty"`
	SHA256     string `json:"sha256"`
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
			"schema": 1, "name": "scatto-go-importer", "version": importerVersion, "protocol": 1,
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
	if err := os.Rename(tmp, out); err != nil {
		return fmt.Errorf("publish inventory: %w", err)
	}
	return json.NewEncoder(os.Stdout).Encode(map[string]any{
		"schema": 1, "status": "scanned", "snapshot_hash": result.manifest.SnapshotHash,
		"files": len(result.inventory.Files), "symbols": result.symbols,
		"blocked_files": result.blocked,
	})
}

type scanResult struct {
	manifest  manifest
	inventory inventory
	symbols   int
	blocked   int
}

func scan(root string) (scanResult, error) {
	fset := token.NewFileSet()
	rootDir, err := os.OpenRoot(root)
	if err != nil {
		return scanResult{}, fmt.Errorf("open source root: %w", err)
	}
	defer rootDir.Close()
	result := scanResult{inventory: inventory{Schema: 1, Analysis: "go_syntax_only"}}
	var moduleFiles []moduleInfo
	var licenseFiles []fileRecord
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
			moduleFiles = append(moduleFiles, moduleInfo{Path: rel, ModulePath: modulePath, GoVersion: goVersion, SHA256: hash})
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
	sort.Strings(digestLines)
	digest := sha256.Sum256([]byte(strings.Join(digestLines, "\n")))
	snapshot := hex.EncodeToString(digest[:])
	result.manifest = manifest{
		Schema: 1, SourceLanguage: "go", Importer: importerInfo{Name: "scatto-go-importer", Version: importerVersion, Protocol: 1},
		SnapshotHash: snapshot, Modules: moduleFiles, LicenseFiles: licenseFiles,
	}
	result.inventory.SnapshotHash = snapshot
	return result, nil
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
