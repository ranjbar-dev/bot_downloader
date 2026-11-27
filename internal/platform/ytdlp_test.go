package platform

import (
	"bytes"
	"context"
	"errors"
	"net/url"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"testing"
)

func TestScanCommandOutputReportsProgressAndPreservesOutput(t *testing.T) {
	var dst bytes.Buffer
	var wg sync.WaitGroup
	wg.Add(1)
	var reported []int
	scanCommandOutput(bytes.NewBufferString("progress: 20.5%\n/tmp/video.mp4\n"), &dst, func(percent int) {
		reported = append(reported, percent)
	}, &wg)
	wg.Wait()
	if strings.Contains(dst.String(), "progress:") {
		t.Fatal("progress will hide download errors in the log")
	}
	if len(reported) != 1 || reported[0] != 20 {
		t.Fatalf("reported = %v, want [20]", reported)
	}
	paths := parsePrintedPaths(dst.String())
	if len(paths) != 1 || paths[0] != "/tmp/video.mp4" {
		t.Fatalf("paths = %v, want [/tmp/video.mp4]", paths)
	}
}

func TestPornhubRetriesSkippedAndOversizedFormats(t *testing.T) {
	dir := t.TempDir()
	fake := filepath.Join(dir, "yt-dlp")
	// Model a skip on Content-Length, an underestimated download, then a fit.
	script := `#!/bin/sh
case "$*" in
  *"b.1["*) echo '[selected]1080p'; exit 0 ;;
  *"b.2["*) truncate -s 1048577 "$MOVIE" ;;
  *"b.3["*) test ! -e "$MOVIE" && truncate -s 1048576 "$MOVIE" || exit 1 ;;
  *) exit 1 ;;
esac
echo "$MOVIE"
`
	if err := os.WriteFile(fake, []byte(script), 0o755); err != nil {
		t.Fatal(err)
	}
	path := filepath.Join(dir, "clip.mkv")
	t.Setenv("MOVIE", path)
	p := NewYtDlpProvider("pornhub", nil, fake, 1)
	files, err := p.DownloadWithProgress(context.Background(), "https://example.org/clip", dir, "", func(int) {})
	if err != nil || len(files) != 1 || files[0].Path != path {
		t.Fatalf("download returned %v, %v", files, err)
	}
	if err := CheckUploadSize(files, 1); err != nil {
		t.Fatal(err)
	}
	if err := os.Truncate(path, (1<<20)+1); err != nil {
		t.Fatal(err)
	}
	if err := CheckUploadSize(files, 1); !errors.Is(err, ErrUploadTooLarge) {
		t.Fatalf("oversized file passed upload check: %v", err)
	}
}

func TestMatchHostsAndGlobs(t *testing.T) {
	p := NewYtDlpProvider("xhamster", []string{"xhamster.com", "*xhamster*", "*xhvid.*"}, "yt-dlp", 0)

	cases := map[string]bool{
		"https://xhamster.com/videos/slug-xhAbC":                true,
		"https://ge.xhamster46.desi/videos/slug-xhAbC":          true,
		"https://www.xhamster42.xxx/videos/slug-xhAbC":          true,
		"https://xhvid.com/videos/slug-xhAbC":                   true,
		"https://youtube.com/watch?v=x":                         false,
		"https://notxhamsterlike.example.com/videos/slug":       true, // glob is deliberately loose
		"https://example.com/redirect?to=https://xhamster.com/": false,
	}
	for raw, want := range cases {
		u, err := url.Parse(raw)
		if err != nil {
			t.Fatalf("parse %s: %v", raw, err)
		}
		if got := p.Match(u); got != want {
			t.Errorf("Match(%s) = %v, want %v", raw, got, want)
		}
	}
}
