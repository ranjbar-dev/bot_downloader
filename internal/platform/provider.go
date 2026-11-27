// Package platform defines the pluggable download-source abstraction.
// Add a new source (YouTube, TikTok, Spotify, ...) by implementing Provider
// and registering it in cmd/igsave-bot/main.go — nothing else in the bot
// needs to change.
package platform

import (
	"context"
	"errors"
	"fmt"
	"net/url"
	"os"
)

type MediaKind int

const (
	KindVideo MediaKind = iota
	KindPhoto
	KindAudio
)

type MediaFile struct {
	Path string
	Kind MediaKind
	// Caption overrides the bot's default "via @bot / link" caption when
	// non-empty — used for content (e.g. Instagram profile info) that needs
	// its own client-facing text instead.
	Caption string
}

var ErrUploadTooLarge = errors.New("file exceeds the upload limit")

func CheckUploadSize(files []MediaFile, maxMB int) error {
	if maxMB <= 0 {
		return nil
	}
	for _, file := range files {
		info, err := os.Stat(file.Path)
		if err != nil {
			return err
		}
		if info.Size() > int64(maxMB)<<20 {
			return fmt.Errorf("%w: %s is %d bytes (limit %d MiB)", ErrUploadTooLarge, info.Name(), info.Size(), maxMB)
		}
	}
	return nil
}

// Provider handles one source site. Match decides ownership of a URL;
// Download fetches the media into destDir and returns the resulting files.
type Provider interface {
	Name() string
	Match(u *url.URL) bool
	Download(ctx context.Context, rawURL string, destDir string) ([]MediaFile, error)
}

// ProgressProvider is an optional extension for providers that can report
// byte-level download progress. Percent is in the inclusive range 0..100.
// The bot falls back to phase-only status updates for providers that do not
// implement it.
type ProgressProvider interface {
	Provider
	DownloadWithProgress(ctx context.Context, rawURL, destDir, quality string, report func(percent int)) ([]MediaFile, error)
}

type Registry struct {
	providers []Provider
}

func NewRegistry(providers ...Provider) *Registry {
	return &Registry{providers: providers}
}

var ErrNoProvider = fmt.Errorf("no provider matches this link")

func (r *Registry) Find(rawURL string) (Provider, error) {
	u, err := url.Parse(rawURL)
	if err != nil {
		return nil, fmt.Errorf("invalid url: %w", err)
	}
	for _, p := range r.providers {
		if p.Match(u) {
			return p, nil
		}
	}
	return nil, ErrNoProvider
}
