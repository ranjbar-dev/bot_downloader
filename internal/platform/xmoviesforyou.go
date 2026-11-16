package platform

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"regexp"
	"time"
)

var (
	xmfyVideoIDRe = regexp.MustCompile(`const videoId = "(\d+)"`)
	xmfyTargetRe  = regexp.MustCompile(`const target = "([\w-]+)"`)
)

// XMoviesForYouProvider downloads from xmoviesforyou. The page itself is just
// a link index (streamtape/mixdrop/dood — none of which yt-dlp supports), and
// yt-dlp's generic extractor picks up a junk `data.url`. The "Stream Online"
// player instead fetches /api/stream/<videoId>?target=<target>, which returns
// an HLS playlist URL; that's what this resolves and hands to yt-dlp.
type XMoviesForYouProvider struct {
	*YtDlpProvider
	client *http.Client
}

func NewXMoviesForYouProvider(binPath string, maxSizeMB int) *XMoviesForYouProvider {
	return &XMoviesForYouProvider{
		YtDlpProvider: NewYtDlpProvider("xmoviesforyou",
			[]string{"xmoviesforyou.com", "www.xmoviesforyou.com"},
			binPath, maxSizeMB),
		client: &http.Client{Timeout: 60 * time.Second},
	}
}

func (p *XMoviesForYouProvider) Download(ctx context.Context, rawURL, destDir string) ([]MediaFile, error) {
	return p.DownloadWithProgress(ctx, rawURL, destDir, "", nil)
}

func (p *XMoviesForYouProvider) DownloadWithProgress(ctx context.Context, rawURL, destDir, _ string, report func(int)) ([]MediaFile, error) {
	streamURL, err := p.streamURL(ctx, rawURL)
	if err != nil {
		// No fallback to the page URL: yt-dlp would "succeed" on the junk data.url.
		return nil, fmt.Errorf("xmoviesforyou: %w", err)
	}
	// The HLS node 403s without the site's Origin/Referer. Passed through the
	// quality slot, which download() splits into extra yt-dlp args.
	headers := "--add-header Origin:https://xmoviesforyou.com --referer https://xmoviesforyou.com/"
	return p.YtDlpProvider.download(ctx, streamURL, destDir, headers, report)
}

func (p *XMoviesForYouProvider) streamURL(ctx context.Context, rawURL string) (string, error) {
	page, err := url.Parse(rawURL)
	if err != nil {
		return "", err
	}
	body, err := p.get(ctx, rawURL, "")
	if err != nil {
		return "", fmt.Errorf("fetch page: %w", err)
	}
	id, target, err := xmfyParsePage(body)
	if err != nil {
		return "", err
	}

	api := url.URL{Scheme: "https", Host: page.Host, Path: "/api/stream/" + id, RawQuery: url.Values{"target": {target}}.Encode()}
	body, err = p.get(ctx, api.String(), rawURL)
	if err != nil {
		return "", fmt.Errorf("stream api: %w", err)
	}
	var resp struct {
		URL   string `json:"url"`
		Error string `json:"error"`
	}
	if err := json.Unmarshal(body, &resp); err != nil {
		return "", fmt.Errorf("stream api: %w", err)
	}
	if resp.URL == "" {
		return "", fmt.Errorf("stream api returned no url (%s)", resp.Error)
	}
	return resp.URL, nil
}

func xmfyParsePage(body []byte) (id, target string, err error) {
	m := xmfyVideoIDRe.FindSubmatch(body)
	if m == nil {
		return "", "", fmt.Errorf("no videoId in page")
	}
	t := xmfyTargetRe.FindSubmatch(body)
	if t == nil {
		return "", "", fmt.Errorf("no stream target in page")
	}
	return string(m[1]), string(t[1]), nil
}

func (p *XMoviesForYouProvider) get(ctx context.Context, rawURL, referer string) ([]byte, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, rawURL, nil)
	if err != nil {
		return nil, err
	}
	req.Header.Set("User-Agent", browserUA)
	if referer != "" {
		req.Header.Set("Referer", referer)
	}
	resp, err := p.client.Do(req)
	if err != nil {
		return nil, err
	}
	defer resp.Body.Close()
	if resp.StatusCode != http.StatusOK {
		return nil, fmt.Errorf("HTTP %d", resp.StatusCode)
	}
	return io.ReadAll(io.LimitReader(resp.Body, 8<<20))
}
