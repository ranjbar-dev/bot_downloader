package bot

import (
	"encoding/json"
	"net/http"
	"net/http/httptest"
	"testing"

	"github.com/PaulSonOfLars/gotgbot/v2"
	"igsave-bot/internal/platform"
)

func TestStartDownloadQueuesBestQualityForTelegramWithoutQuestions(t *testing.T) {
	calls := 0
	server := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		calls++
		var params map[string]string
		if err := json.NewDecoder(r.Body).Decode(&params); err != nil {
			t.Error(err)
		}
		if got := params["text"]; got != progressText(phaseQueued, 0) {
			t.Errorf("unexpected question or status: %q", got)
		}
		if got := params["reply_markup"]; got != "" {
			t.Errorf("unexpected choice keyboard: %s", got)
		}
		w.Header().Set("Content-Type", "application/json")
		_, _ = w.Write([]byte(`{"ok":true,"result":{"message_id":1,"chat":{"id":1,"type":"private"},"date":1,"text":"queued"}}`))
	}))
	defer server.Close()
	b, err := gotgbot.NewBot("123:test", &gotgbot.BotOpts{DisableTokenCheck: true, BotClient: &gotgbot.BaseBotClient{DefaultRequestOpts: &gotgbot.RequestOpts{APIURL: server.URL}}})
	if err != nil {
		t.Fatal(err)
	}
	bot := &Bot{jobs: make(chan job, 1)}
	provider := platform.NewYtDlpProviderWithQuality("youtube", []string{"youtube.com"}, "unused", 0, platform.YouTubeQualities)
	if err := bot.startDownload(b, job{b: b, chatID: 1, provider: provider, rawURL: "https://youtube.com/watch?v=test", delivery: deliveryDirect, quality: "-f worst"}); err != nil {
		t.Fatal(err)
	}
	select {
	case j := <-bot.jobs:
		defer j.tracker.stop()
		if j.delivery != deliveryTelegram || j.quality != "" {
			t.Fatalf("queued delivery=%q quality=%q; want Telegram and provider best", j.delivery, j.quality)
		}
	default:
		t.Fatal("request was not queued automatically")
	}
	if calls != 1 {
		t.Fatalf("API calls = %d, want one queue status", calls)
	}
}
