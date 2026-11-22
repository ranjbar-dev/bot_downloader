package main

import (
	"log"
	"os"
	"path/filepath"

	"igsave-bot/internal/bot"
	"igsave-bot/internal/config"
	"igsave-bot/internal/platform"
	"igsave-bot/internal/store"
)

func main() {
	cfg, err := config.Load()
	if err != nil {
		log.Fatal(err)
	}

	if err := os.MkdirAll(cfg.CacheDir, 0o755); err != nil {
		log.Fatal("create cache dir:", err)
	}
	if err := os.MkdirAll(filepath.Dir(cfg.DBPath), 0o755); err != nil {
		log.Fatal("create db dir:", err)
	}

	members, err := store.Open(cfg.DBPath)
	if err != nil {
		log.Fatal("open member store:", err)
	}
	defer members.Close()

	// New sources go here: one more NewYtDlpProvider (or a custom Provider
	// for non-yt-dlp sites like Spotify) plus a line in this list.
	registry := platform.NewRegistry(
		platform.NewInstagramProvider(cfg.YtDlpPath, cfg.MaxUploadMB),
		platform.NewXProvider(cfg.YtDlpPath, cfg.MaxUploadMB),
		platform.NewYtDlpProvider("tiktok",
			[]string{"tiktok.com", "www.tiktok.com", "m.tiktok.com", "vm.tiktok.com", "vt.tiktok.com"},
			cfg.YtDlpPath, cfg.MaxUploadMB),
		platform.NewYtDlpProviderWithQuality("youtube",
			[]string{"youtube.com", "www.youtube.com", "m.youtube.com", "music.youtube.com", "youtu.be"},
			cfg.YtDlpPath, cfg.MaxUploadMB, platform.YouTubeQualities),
		platform.NewYtDlpProviderWithQuality("pornhub",
			[]string{"pornhub.com", "www.pornhub.com", "pornhub.org", "www.pornhub.org"},
			cfg.YtDlpPath, cfg.MaxUploadMB, platform.VideoQualities),
		platform.NewXHamsterProvider(cfg.YtDlpPath, cfg.MaxUploadMB),
		platform.NewYtDlpProviderWithQuality("wow",
			[]string{"wow.xxx", "www.wow.xxx", "wowxxx.to", "www.wowxxx.to"},
			cfg.YtDlpPath, cfg.MaxUploadMB, platform.VideoQualities),
		platform.NewPornFlipProvider(cfg.YtDlpPath, cfg.MaxUploadMB),
		platform.NewYtDlpProviderWithQuality("pornzog",
			[]string{"pornzog.com", "www.pornzog.com"},
			cfg.YtDlpPath, cfg.MaxUploadMB, platform.VideoQualities),
		platform.NewYtDlpProviderWithQuality("xxbrits",
			[]string{"xxbrits.com", "www.xxbrits.com"},
			cfg.YtDlpPath, cfg.MaxUploadMB, platform.VideoQualities),
		platform.NewYtDlpProviderWithQuality("foxtube",
			[]string{"foxtube.com", "www.foxtube.com"},
			cfg.YtDlpPath, cfg.MaxUploadMB, platform.VideoQualities),
		platform.NewYtDlpProviderWithQuality("tube8",
			[]string{"tube8.fr", "www.tube8.fr"},
			cfg.YtDlpPath, cfg.MaxUploadMB, platform.VideoQualities),
		platform.NewYtDlpProviderWithQuality("inxxx",
			[]string{"inxxx.com", "www.inxxx.com"},
			cfg.YtDlpPath, cfg.MaxUploadMB, platform.VideoQualities),
		platform.NewYtDlpProviderWithQuality("fpo",
			[]string{"fpo.xxx", "www.fpo.xxx"},
			cfg.YtDlpPath, cfg.MaxUploadMB, platform.VideoQualities),
		platform.NewXMoviesForYouProvider(cfg.YtDlpPath, cfg.MaxUploadMB),
		platform.NewSpotifyProvider(cfg.YtDlpPath, cfg.MaxUploadMB),
	)

	b := bot.New(cfg, registry, members)
	if err := b.Run(); err != nil {
		log.Fatal(err)
	}
}
