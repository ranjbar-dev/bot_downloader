package bot

import (
	"errors"
	"sync/atomic"
	"time"

	"github.com/PaulSonOfLars/gotgbot/v2"
)

// floodUntil is the unix-nano time Telegram's last 429 told us to wait until.
// shortcut: one bot-wide value, not per chat - a flood in one chat also pauses
// progress edits in others (cosmetic only); key it by chat if that bites.
var floodUntil atomic.Int64

// floodWait reports how long err (a Telegram 429) asks us to back off, and
// records it so progress edits stand down meanwhile. 0 = not a flood error.
func floodWait(err error) time.Duration {
	var tgErr *gotgbot.TelegramError
	if !errors.As(err, &tgErr) || tgErr.Code != 429 || tgErr.ResponseParams == nil {
		return 0
	}
	wait := time.Duration(tgErr.ResponseParams.RetryAfter+1) * time.Second
	floodUntil.Store(time.Now().Add(wait).UnixNano())
	return wait
}

func flooded() bool { return time.Now().UnixNano() < floodUntil.Load() }

var floodSleep = time.Sleep // swapped in tests

// retryFlood runs send, waiting out Telegram flood-control 429s instead of
// dropping the message. send must rebuild its inputs each call (a file reader
// is consumed by the failed attempt).
func retryFlood(send func() error) error {
	for attempt := 0; ; attempt++ {
		err := send()
		wait := floodWait(err)
		if wait == 0 || attempt >= 5 {
			return err
		}
		floodSleep(wait)
	}
}
