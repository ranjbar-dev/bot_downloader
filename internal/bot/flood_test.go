package bot

import (
	"errors"
	"testing"
	"time"

	"github.com/PaulSonOfLars/gotgbot/v2"
)

func TestRetryFloodWaitsOut429(t *testing.T) {
	var slept []time.Duration
	floodSleep = func(d time.Duration) { slept = append(slept, d) }
	defer func() { floodSleep = time.Sleep }()

	flood := &gotgbot.TelegramError{Code: 429, ResponseParams: &gotgbot.ResponseParameters{RetryAfter: 3}}
	calls := 0
	err := retryFlood(func() error {
		calls++
		if calls < 3 {
			return flood
		}
		return nil
	})
	if err != nil || calls != 3 || len(slept) != 2 || slept[0] != 4*time.Second {
		t.Fatalf("err=%v calls=%d slept=%v", err, calls, slept)
	}
	if !flooded() {
		t.Fatal("expected progress edits to be paused after a 429")
	}

	other := errors.New("boom")
	calls = 0
	if err := retryFlood(func() error { calls++; return other }); err != other || calls != 1 {
		t.Fatalf("non-flood error must not retry: err=%v calls=%d", err, calls)
	}
}
