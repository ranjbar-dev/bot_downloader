package platform

import (
	"context"
	"encoding/json"
	"fmt"
	"io"
	"net/http"
	"net/url"
	"regexp"
	"strconv"
	"strings"
	"time"
)

var (
	xmfyVideoIDRe = regexp.MustCompile(`const videoId = "(\d+)"`)
	xmfyTargetRe  = regexp.MustCompile(`const target = "([\w-]+)"`)
	// MixDrop rotates domains (mixdrop.ag → mxdrop.click, mixdrp.*, ...).
	mixdropLinkRe = regexp.MustCompile(`https?://([\w.-]*mi?xdro?p[\w.-]*)/[fe]/(\w+)`)
	mixdropWurlRe = regexp.MustCompile(`MDCore\.wurl="([^"]+)"`)
	packerRe      = regexp.MustCompile(`\}\('(.*?)',(\d+),\d+,'(.*?)'\.split\('\|'\)`)
	packerWordRe  = regexp.MustCompile(`\b\w+\b`)
)

// mixdropUA must have no spaces: it goes through the quality slot, which
// download() splits on whitespace. The MixDrop token is bound to the UA that
// fetched the embed, so the same string is used for both requests.
const mixdropUA = "Mozilla/5.0"

// XMoviesForYouProvider downloads from xmoviesforyou. The page itself is just
// a link index (streamtape/mixdrop/dood — none of which yt-dlp supports), and
// yt-dlp's generic extractor picks up a junk `data.url`. The "Stream Online"
// player instead fetches /api/stream/<videoId>?target=<target>, which returns
// an HLS playlist URL; that's what this resolves and hands to yt-dlp.
// Older posts have no player, only mirror links; for those it falls back to
// the MixDrop mirror (the only one still alive in practice).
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
	streamURL, args, err := p.streamURL(ctx, rawURL)
	if err != nil {
		// No fallback to the page URL: yt-dlp would "succeed" on the junk data.url.
		return nil, fmt.Errorf("xmoviesforyou: %w", err)
	}
	// args (headers) go through the quality slot, which download() splits
	// into extra yt-dlp args.
	return p.YtDlpProvider.download(ctx, streamURL, destDir, args, report)
}

// streamURL returns the media URL plus the extra yt-dlp args it needs.
func (p *XMoviesForYouProvider) streamURL(ctx context.Context, rawURL string) (string, string, error) {
	page, err := url.Parse(rawURL)
	if err != nil {
		return "", "", err
	}
	body, err := p.get(ctx, rawURL, "", browserUA)
	if err != nil {
		return "", "", fmt.Errorf("fetch page: %w", err)
	}
	id, target, err := xmfyParsePage(body)
	if err != nil {
		if m := mixdropLinkRe.FindSubmatch(body); m != nil {
			return p.mixdropURL(ctx, string(m[1]), string(m[2]))
		}
		return "", "", fmt.Errorf("%w, and no MixDrop mirror", err)
	}
	u, err := p.hlsURL(ctx, page.Host, id, target, rawURL)
	// The HLS node 403s without the site's Origin/Referer.
	return u, "--add-header Origin:https://xmoviesforyou.com --referer https://xmoviesforyou.com/", err
}

func (p *XMoviesForYouProvider) hlsURL(ctx context.Context, host, id, target, rawURL string) (string, error) {
	api := url.URL{Scheme: "https", Host: host, Path: "/api/stream/" + id, RawQuery: url.Values{"target": {target}}.Encode()}
	body, err := p.get(ctx, api.String(), rawURL, browserUA)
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

// mixdropURL resolves a MixDrop file to its direct mp4: the embed page holds
// a P.A.C.K.E.R.-packed script that sets MDCore.wurl.
func (p *XMoviesForYouProvider) mixdropURL(ctx context.Context, host, id string) (string, string, error) {
	origin := "https://" + host + "/"
	body, err := p.get(ctx, origin+"e/"+id, origin, mixdropUA)
	if err != nil {
		return "", "", fmt.Errorf("mixdrop embed: %w", err)
	}
	m := mixdropWurlRe.FindStringSubmatch(unpackJS(string(body)))
	if m == nil {
		return "", "", fmt.Errorf("mixdrop: no video url (file removed?)")
	}
	u := m[1]
	if strings.HasPrefix(u, "//") {
		u = "https:" + u
	}
	return u, "--referer " + origin + " --user-agent " + mixdropUA, nil
}

// unpackJS expands a Dean Edwards P.A.C.K.E.R. eval blob; returns src
// unchanged if there is none.
func unpackJS(src string) string {
	m := packerRe.FindStringSubmatch(src)
	if m == nil {
		return src
	}
	base, _ := strconv.Atoi(m[2])
	words := strings.Split(m[3], "|")
	const digits = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"
	return packerWordRe.ReplaceAllStringFunc(m[1], func(w string) string {
		n := 0
		for i := 0; i < len(w); i++ {
			d := strings.IndexByte(digits, w[i])
			if d < 0 || d >= base {
				return w
			}
			n = n*base + d
		}
		if n < len(words) && words[n] != "" {
			return words[n]
		}
		return w
	})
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

func (p *XMoviesForYouProvider) get(ctx context.Context, rawURL, referer, ua string) ([]byte, error) {
	req, err := http.NewRequestWithContext(ctx, http.MethodGet, rawURL, nil)
	if err != nil {
		return nil, err
	}
	req.Header.Set("User-Agent", ua)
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
