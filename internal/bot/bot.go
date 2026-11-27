// Package bot wires Telegram updates to the platform.Registry. It knows
// nothing about Instagram/YouTube/etc specifically — it only deals in
// platform.Provider and platform.MediaFile, so new sources need zero changes
// here.
package bot

import (
	"context"
	"errors"
	"fmt"
	"log"
	"os"
	"path/filepath"
	"regexp"
	"strconv"
	"strings"
	"sync"
	"time"

	"github.com/PaulSonOfLars/gotgbot/v2"
	"github.com/PaulSonOfLars/gotgbot/v2/ext"
	"github.com/PaulSonOfLars/gotgbot/v2/ext/handlers"
	"github.com/PaulSonOfLars/gotgbot/v2/ext/handlers/filters/callbackquery"
	"github.com/PaulSonOfLars/gotgbot/v2/ext/handlers/filters/chatmember"
	"github.com/PaulSonOfLars/gotgbot/v2/ext/handlers/filters/message"

	"igsave-bot/internal/cache"
	"igsave-bot/internal/config"
	"igsave-bot/internal/platform"
	"igsave-bot/internal/store"
)

var urlRe = regexp.MustCompile(`https?://\S+`)

const checkJoinCallback = "check_join"
const qualityCallbackPrefix = "q:"
const instagramCallbackPrefix = "ig:"
const deliveryCallbackPrefix = "delivery:"

type deliveryMode string

const (
	deliveryDirect   deliveryMode = "direct"
	deliveryTelegram deliveryMode = "telegram"
	deliveryBoth     deliveryMode = "both"
)

// instagramProfileQuality is a sentinel stored in job.quality to route a
// profile-link job to InstagramProfile.DownloadProfile instead of the
// regular Download/DownloadWithQuality path — Instagram never sets a real
// quality itself, so the field is free to reuse as a mode discriminator.
const instagramProfileQuality = "profile"

type Bot struct {
	cfg         *config.Config
	registry    *platform.Registry
	gate        *gate
	limiter     *rateLimiter
	cache       *cache.Cache
	jobs        chan job
	botUsername string

	pendingMu       sync.Mutex
	pending         map[int64]job // last blocked request per user, retried from the "I joined" button
	pendingDelivery map[int64]job // last request per user awaiting a delivery-mode pick
	pendingQuality  map[int64]job // last request per user awaiting a quality pick
}

type job struct {
	b           *gotgbot.Bot
	chatID      int64
	userID      int64
	rawURL      string
	provider    platform.Provider
	quality     string             // Value from platform.Quality, "" if provider has no quality choice
	qualities   []platform.Quality // ladder shown for this request, cached so handleQuality resolves against the same list it was built from
	delivery    deliveryMode
	statusMsgID int64
	tracker     *statusTracker
}

func New(cfg *config.Config, registry *platform.Registry, members *store.Store) *Bot {
	return &Bot{
		cfg:             cfg,
		registry:        registry,
		gate:            newGate(cfg.GateChannel, cfg.GateInviteLink, members),
		limiter:         newRateLimiter(30, 10*time.Minute),
		cache:           cache.New(cfg.CacheDir, time.Duration(cfg.CacheTTLSeconds)*time.Second, int64(cfg.CacheMaxMB)*1024*1024),
		jobs:            make(chan job, 50),
		pending:         make(map[int64]job),
		pendingDelivery: make(map[int64]job),
		pendingQuality:  make(map[int64]job),
	}
}

func (bot *Bot) Run() error {
	if err := bot.startDownloadServer(); err != nil {
		return err
	}
	var botOpts *gotgbot.BotOpts
	if bot.cfg.BotAPIURL != "" {
		// The default 5s per-request timeout is fine against the public API,
		// where 50MB is the ceiling. A local server sends multi-GB files to
		// Telegram while our POST is still open, so the send call can block for
		// minutes - that timeout has to cover the whole transfer, not just the
		// handover.
		botOpts = &gotgbot.BotOpts{
			BotClient: &gotgbot.BaseBotClient{
				DefaultRequestOpts: &gotgbot.RequestOpts{
					APIURL:  bot.cfg.BotAPIURL,
					Timeout: 15 * time.Minute,
				},
			},
		}
	}
	b, err := gotgbot.NewBot(bot.cfg.BotToken, botOpts)
	if err != nil {
		return fmt.Errorf("new bot: %w", err)
	}

	bot.cache.EnforceCap()
	for i := 0; i < bot.cfg.WorkerCount; i++ {
		go bot.worker()
	}
	go bot.cache.SweepLoop(nil)

	dispatcher := ext.NewDispatcher(&ext.DispatcherOpts{
		Error: func(b *gotgbot.Bot, ctx *ext.Context, err error) ext.DispatcherAction {
			log.Println("update error:", err)
			return ext.DispatcherActionNoop
		},
	})
	dispatcher.AddHandler(handlers.NewCommand("start", bot.handleStart))
	dispatcher.AddHandler(handlers.NewMessage(message.Text, bot.handleMessage))
	dispatcher.AddHandler(handlers.NewCallback(callbackquery.Equal(checkJoinCallback), bot.handleCheckJoin))
	dispatcher.AddHandler(handlers.NewCallback(callbackquery.Prefix(deliveryCallbackPrefix), bot.handleDelivery))
	dispatcher.AddHandler(handlers.NewCallback(callbackquery.Prefix(qualityCallbackPrefix), bot.handleQuality))
	dispatcher.AddHandler(handlers.NewCallback(callbackquery.Prefix(instagramCallbackPrefix), bot.handleInstagramChoice))
	dispatcher.AddHandler(handlers.NewChatMember(chatmember.ChatId(bot.cfg.GateChannel), bot.handleChatMember))

	updater := ext.NewUpdater(dispatcher, nil)
	if err := updater.StartPolling(b, &ext.PollingOpts{
		DropPendingUpdates: true,
		GetUpdatesOpts: &gotgbot.GetUpdatesOpts{
			// chat_member must be requested explicitly - it's not in Telegram's
			// default update set. This is what keeps the gate's member store
			// live as users join/leave the channel.
			AllowedUpdates: []string{"message", "callback_query", "chat_member"},
		},
	}); err != nil {
		return fmt.Errorf("start polling: %w", err)
	}
	bot.botUsername = b.User.Username
	log.Println("igsave-bot running as", b.User.Username)
	updater.Idle()
	return nil
}

func (bot *Bot) handleStart(b *gotgbot.Bot, ctx *ext.Context) error {
	_, err := ctx.EffectiveMessage.Reply(b,
		"👋 Send an Instagram, X (Twitter), TikTok, YouTube, or Spotify link to download it. You need to be a member of our channel to use this bot.",
		&gotgbot.SendMessageOpts{ReplyMarkup: bot.joinKeyboard()})
	return err
}

// joinKeyboard is the inline keyboard attached to the "please join" reply:
// a link to the channel plus a callback button to re-check membership.
func (bot *Bot) joinKeyboard() gotgbot.InlineKeyboardMarkup {
	return gotgbot.InlineKeyboardMarkup{
		InlineKeyboard: [][]gotgbot.InlineKeyboardButton{
			{{Text: "📢 Join Channel", Url: bot.cfg.GateInviteLink}},
			{{Text: "✅ I joined the channel", CallbackData: checkJoinCallback}},
		},
	}
}

// handleChatMember keeps the gate's SQLite member store live: every join,
// leave, kick, or promotion in the gate channel updates the row for that
// user immediately, so gate.allowed can answer from the store instead of
// calling GetChatMember on every message.
func (bot *Bot) handleChatMember(b *gotgbot.Bot, ctx *ext.Context) error {
	cm := ctx.ChatMember
	userID := cm.NewChatMember.GetUser().Id
	status := cm.NewChatMember.GetStatus()
	return bot.gate.store.Upsert(userID, status, cm.Date)
}

func (bot *Bot) handleMessage(b *gotgbot.Bot, ctx *ext.Context) error {
	msg := ctx.EffectiveMessage
	for _, rawURL := range urlRe.FindAllString(msg.Text, -1) {
		if err := bot.handleURL(b, ctx, rawURL); err != nil {
			log.Println("handle link failed:", err)
		}
	}
	return nil
}

func (bot *Bot) handleURL(b *gotgbot.Bot, ctx *ext.Context, rawURL string) error {
	msg := ctx.EffectiveMessage
	userID := ctx.EffectiveUser.Id

	provider, err := bot.registry.Find(rawURL)
	if err != nil {
		_, replyErr := msg.Reply(b, "🚫 That link isn't supported.", nil)
		return replyErr
	}

	j := job{b: b, chatID: ctx.EffectiveChat.Id, userID: userID, rawURL: rawURL, provider: provider}

	allowed, err := bot.gate.allowed(b, userID)
	if err != nil {
		log.Println("gate check failed:", err)
		_, replyErr := msg.Reply(b, "⚠️ Couldn't verify membership, try again shortly.", nil)
		return replyErr
	}
	if !allowed {
		bot.setPending(userID, j)
		if bot.gate.shouldNotify(userID) {
			_, replyErr := msg.Reply(b, "🔒 You need to join our channel to use this bot.",
				&gotgbot.SendMessageOpts{ReplyMarkup: bot.joinKeyboard()})
			return replyErr
		}
		return nil
	}

	if !bot.limiter.allow(userID) {
		_, replyErr := msg.Reply(b, "⏳ Too many requests, slow down.", nil)
		return replyErr
	}

	return bot.startDownload(b, j)
}

// startDownload sends every new request to Telegram at the provider's best quality.
func (bot *Bot) startDownload(b *gotgbot.Bot, j job) error {
	j.delivery = deliveryTelegram
	j.quality = ""
	return bot.promptNextChoice(b, j)
}

func (bot *Bot) promptNextChoice(b *gotgbot.Bot, j job) error {
	if ip, ok := j.provider.(platform.InstagramProfile); ok && ip.IsProfileURL(j.rawURL) {
		j.quality = instagramProfileQuality
	}
	return bot.enqueue(b, j)
}

// qualityKeyboard renders each Quality as its own button row, the button's
// callback data carrying only the option's index into that provider's
// Qualities() slice (never the format string itself, which can run long).
func qualityKeyboard(qualities []platform.Quality) gotgbot.InlineKeyboardMarkup {
	rows := make([][]gotgbot.InlineKeyboardButton, 0, len(qualities))
	for i, q := range qualities {
		rows = append(rows, []gotgbot.InlineKeyboardButton{
			{Text: q.Label, CallbackData: fmt.Sprintf("%s%d", qualityCallbackPrefix, i)},
		})
	}
	return gotgbot.InlineKeyboardMarkup{InlineKeyboard: rows}
}

func instagramKeyboard() gotgbot.InlineKeyboardMarkup {
	return gotgbot.InlineKeyboardMarkup{InlineKeyboard: [][]gotgbot.InlineKeyboardButton{
		{{Text: "📖 Stories", CallbackData: instagramCallbackPrefix + "story"}},
		{{Text: "👤 Profile info", CallbackData: instagramCallbackPrefix + "profile"}},
	}}
}

// enqueue sends the "In queue..." status message and starts its tracker,
// then submits j to the worker pool with that message's ID attached so
// process() can delete it once the content is sent. If the pool is full,
// the status message is edited to a busy notice and the job is dropped.
func (bot *Bot) enqueue(b *gotgbot.Bot, j job) error {
	var status *gotgbot.Message
	err := retryFlood(func() (err error) {
		status, err = b.SendMessage(j.chatID, progressText(phaseQueued, 0), nil)
		return err
	})
	if err != nil {
		return err
	}
	j.statusMsgID = status.MessageId
	j.tracker = newStatusTracker(j)

	select {
	case bot.jobs <- j:
		return nil
	default:
		j.tracker.stop()
		_, _, err := status.EditText(b, "🚦 Bot's busy, try again in a moment.", nil)
		return err
	}
}

func (bot *Bot) setPending(userID int64, j job) {
	bot.pendingMu.Lock()
	bot.pending[userID] = j
	bot.pendingMu.Unlock()
}

func (bot *Bot) takePending(userID int64) (job, bool) {
	bot.pendingMu.Lock()
	defer bot.pendingMu.Unlock()
	j, ok := bot.pending[userID]
	if ok {
		delete(bot.pending, userID)
	}
	return j, ok
}

func (bot *Bot) setPendingDelivery(userID int64, j job) {
	bot.pendingMu.Lock()
	bot.pendingDelivery[userID] = j
	bot.pendingMu.Unlock()
}

func (bot *Bot) takePendingDelivery(userID int64) (job, bool) {
	bot.pendingMu.Lock()
	defer bot.pendingMu.Unlock()
	j, ok := bot.pendingDelivery[userID]
	if ok {
		delete(bot.pendingDelivery, userID)
	}
	return j, ok
}

func (bot *Bot) setPendingQuality(userID int64, j job) {
	bot.pendingMu.Lock()
	bot.pendingQuality[userID] = j
	bot.pendingMu.Unlock()
}

func (bot *Bot) takePendingQuality(userID int64) (job, bool) {
	bot.pendingMu.Lock()
	defer bot.pendingMu.Unlock()
	j, ok := bot.pendingQuality[userID]
	if ok {
		delete(bot.pendingQuality, userID)
	}
	return j, ok
}

func (bot *Bot) handleDelivery(b *gotgbot.Bot, ctx *ext.Context) error {
	cq := ctx.CallbackQuery
	userID := ctx.EffectiveUser.Id

	j, ok := bot.takePendingDelivery(userID)
	if !ok {
		_, _ = cq.Answer(b, &gotgbot.AnswerCallbackQueryOpts{Text: "⌛ That request expired, send the link again.", ShowAlert: true})
		return nil
	}
	mode := deliveryMode(strings.TrimPrefix(cq.Data, deliveryCallbackPrefix))
	if mode != deliveryDirect && mode != deliveryTelegram && mode != deliveryBoth {
		_, _ = cq.Answer(b, &gotgbot.AnswerCallbackQueryOpts{Text: "❌ Invalid choice.", ShowAlert: true})
		return nil
	}
	if mode != deliveryTelegram && bot.cfg.DirectDownloadBaseURL == "" {
		bot.setPendingDelivery(userID, j)
		_, _ = cq.Answer(b, &gotgbot.AnswerCallbackQueryOpts{Text: "⚠️ Direct downloads aren't configured. Choose Telegram download.", ShowAlert: true})
		return nil
	}

	j.delivery = mode
	deleteCallbackMessage(b, cq)
	_, _ = cq.Answer(b, &gotgbot.AnswerCallbackQueryOpts{Text: "✅ " + deliveryLabel(mode)})
	return bot.promptNextChoice(b, j)
}

func deliveryLabel(mode deliveryMode) string {
	switch mode {
	case deliveryDirect:
		return "Direct download"
	case deliveryBoth:
		return "Telegram + direct download"
	default:
		return "Telegram download"
	}
}

func deleteCallbackMessage(b *gotgbot.Bot, cq *gotgbot.CallbackQuery) {
	if cq.Message == nil {
		return
	}
	if _, err := cq.Message.Delete(b, nil); err != nil {
		log.Println("delete choice message failed:", err)
	}
}

// handleQuality responds to a quality-selection button: resolves the picked
// index against the pending job's own cached qualities ladder (never
// trusting the callback's format string directly, and never re-probing —
// that ladder is what the user was actually shown) and enqueues the download.
func (bot *Bot) handleQuality(b *gotgbot.Bot, ctx *ext.Context) error {
	cq := ctx.CallbackQuery
	userID := ctx.EffectiveUser.Id

	j, ok := bot.takePendingQuality(userID)
	if !ok {
		_, _ = cq.Answer(b, &gotgbot.AnswerCallbackQueryOpts{Text: "⌛ That request expired, send the link again.", ShowAlert: true})
		return nil
	}
	idx, err := strconv.Atoi(strings.TrimPrefix(cq.Data, qualityCallbackPrefix))
	if err != nil || idx < 0 || idx >= len(j.qualities) {
		_, _ = cq.Answer(b, &gotgbot.AnswerCallbackQueryOpts{Text: "❌ Invalid choice.", ShowAlert: true})
		return nil
	}

	j.quality = j.qualities[idx].Value
	deleteCallbackMessage(b, cq)
	_, _ = cq.Answer(b, &gotgbot.AnswerCallbackQueryOpts{Text: "✅ " + j.qualities[idx].Label})
	return bot.enqueue(b, j)
}

// handleInstagramChoice responds to the story-vs-profile-info prompt shown
// for a plain Instagram profile link. Stories aren't implemented yet — they
// need an authenticated session, which this bot doesn't have — so that
// choice just replies unsupported. Profile info enqueues the job with the
// instagramProfileQuality sentinel so download() routes it to DownloadProfile.
func (bot *Bot) handleInstagramChoice(b *gotgbot.Bot, ctx *ext.Context) error {
	cq := ctx.CallbackQuery
	userID := ctx.EffectiveUser.Id

	j, ok := bot.takePendingQuality(userID)
	if !ok {
		_, _ = cq.Answer(b, &gotgbot.AnswerCallbackQueryOpts{Text: "⌛ That request expired, send the link again.", ShowAlert: true})
		return nil
	}

	if strings.TrimPrefix(cq.Data, instagramCallbackPrefix) == "story" {
		deleteCallbackMessage(b, cq)
		_, _ = cq.Answer(b, &gotgbot.AnswerCallbackQueryOpts{Text: "🚫 Story downloads aren't supported yet.", ShowAlert: true})
		return nil
	}

	j.quality = instagramProfileQuality
	deleteCallbackMessage(b, cq)
	_, _ = cq.Answer(b, &gotgbot.AnswerCallbackQueryOpts{Text: "👤 Profile info"})
	return bot.enqueue(b, j)
}

// handleCheckJoin responds to the "I joined the channel" button: re-checks
// membership and, if it now passes, runs the request that triggered the gate.
func (bot *Bot) handleCheckJoin(b *gotgbot.Bot, ctx *ext.Context) error {
	cq := ctx.CallbackQuery
	userID := ctx.EffectiveUser.Id

	allowed, err := bot.gate.allowed(b, userID)
	if err != nil {
		log.Println("gate check failed:", err)
		_, _ = cq.Answer(b, &gotgbot.AnswerCallbackQueryOpts{Text: "⚠️ Couldn't verify membership, try again shortly.", ShowAlert: true})
		return nil
	}
	if !allowed {
		_, _ = cq.Answer(b, &gotgbot.AnswerCallbackQueryOpts{Text: "❌ You haven't joined the channel yet.", ShowAlert: true})
		return nil
	}

	j, ok := bot.takePending(userID)
	if !ok {
		_, _ = cq.Answer(b, &gotgbot.AnswerCallbackQueryOpts{Text: "✅ You're in! Send a link to get started.", ShowAlert: true})
		return nil
	}

	err = bot.startDownload(b, j)
	_, _ = cq.Answer(b, &gotgbot.AnswerCallbackQueryOpts{Text: "✅ Joined!"})
	return err
}

func (bot *Bot) worker() {
	for j := range bot.jobs {
		bot.process(j)
		bot.cache.EnforceCap()
	}
}

func (bot *Bot) process(j job) {
	tracker := j.tracker
	tracker.setPhase(phaseDownloading)
	defer tracker.stop()

	key := cache.Key(j.rawURL, j.quality)
	release := bot.cache.Lock(key)
	defer release()

	files, hit := bot.cache.Lookup(key)
	if hit && j.provider.Name() == "pornhub" && j.quality == "" && j.delivery != deliveryDirect {
		hit = platform.CheckUploadSize(files, bot.cfg.MaxUploadMB) == nil
	}
	if !hit {
		var err error
		files, err = bot.download(j, key, tracker.setDownloadPercent)
		if err != nil {
			log.Printf("download failed [%s %s]: %v", j.provider.Name(), key, err)
			tracker.stop()
			bot.sendError(j, "❌ Couldn't download that — post may be private, removed, or too large.")
			return
		}
	}
	tracker.setPhase(phaseProcessing)

	if j.delivery == deliveryDirect || j.delivery == deliveryBoth {
		tracker.setPhase(phaseDirectLink)
		if j.delivery == deliveryDirect {
			tracker.stop()
			if err := bot.finishWithDirectLinks(j, files, "✅ Your direct download is ready."); err != nil {
				log.Println("direct link failed:", err)
				bot.sendError(j, "❌ Downloaded it, but couldn't create the direct link.")
			}
			return
		}
	}

	tracker.setPhase(phaseUploading)
	if err := bot.sendFiles(j, files); err != nil {
		log.Printf("send failed [%s %s]: %v", j.provider.Name(), key, err)
		tracker.stop()
		if errors.Is(err, platform.ErrUploadTooLarge) {
			bot.sendError(j, fmt.Sprintf("❌ This file exceeds the %d MiB Telegram upload limit.", bot.cfg.MaxUploadMB))
			return
		}
		bot.sendError(j, "❌ Downloaded it, but couldn't send it back — try again later.")
		return
	}

	tracker.stop()
	if j.delivery == deliveryBoth {
		if err := bot.finishWithDirectLinks(j, files, "✅ Telegram upload complete. Direct download is ready too."); err != nil {
			log.Println("direct link failed:", err)
			bot.sendError(j, "⚠️ Telegram upload finished, but the direct link couldn't be created.")
		}
		return
	}

	if _, err := j.b.DeleteMessage(j.chatID, j.statusMsgID, nil); err != nil {
		log.Println("delete status message failed:", err)
	}
}

// download runs the provider into the cache dir for key and marks the
// entry done on success. Caller must hold the key's cache lock.
func (bot *Bot) download(j job, key string, report func(int)) ([]platform.MediaFile, error) {
	dir, err := bot.cache.PrepareDir(key)
	if err != nil {
		return nil, fmt.Errorf("prepare cache dir: %w", err)
	}

	ctx, cancel := context.WithTimeout(context.Background(), time.Duration(bot.cfg.JobTimeoutSeconds)*time.Second)
	defer cancel()

	var files []platform.MediaFile
	switch {
	case j.quality == instagramProfileQuality:
		files, err = j.provider.(platform.InstagramProfile).DownloadProfile(ctx, j.rawURL, dir)
	case implementsProgress(j.provider):
		files, err = j.provider.(platform.ProgressProvider).DownloadWithProgress(ctx, j.rawURL, dir, j.quality, report)
	case j.quality != "":
		files, err = j.provider.(platform.QualityProvider).DownloadWithQuality(ctx, j.rawURL, dir, j.quality)
	default:
		files, err = j.provider.Download(ctx, j.rawURL, dir)
	}
	if err != nil {
		bot.cache.Abandon(key)
		return nil, err
	}
	if err := bot.cache.MarkDone(key); err != nil {
		log.Println("cache: mark done failed:", err)
	}
	return files, nil
}

func implementsProgress(provider platform.Provider) bool {
	_, ok := provider.(platform.ProgressProvider)
	return ok
}

func (bot *Bot) sendError(j job, text string) {
	if j.statusMsgID != 0 {
		if _, _, err := j.b.EditMessageText(text, &gotgbot.EditMessageTextOpts{ChatId: j.chatID, MessageId: j.statusMsgID}); err == nil {
			return
		}
	}
	if err := retryFlood(func() error { _, err := j.b.SendMessage(j.chatID, text, nil); return err }); err != nil {
		log.Println("send error message failed:", err)
	}
}

func (bot *Bot) sendFiles(j job, files []platform.MediaFile) error {
	if err := platform.CheckUploadSize(files, bot.cfg.MaxUploadMB); err != nil {
		return err
	}
	if len(files) == 1 {
		return retryFlood(func() error { return bot.sendSingle(j, files[0]) })
	}
	return bot.sendGroup(j, files)
}

// caption builds the client-facing caption attached to sent content: which
// bot served it and the original link it came from.
func (bot *Bot) caption(j job) string {
	if bot.botUsername == "" {
		return fmt.Sprintf("🔗 %s", j.rawURL)
	}
	return fmt.Sprintf("📥 via @%s\n🔗 %s", bot.botUsername, j.rawURL)
}

// mediaInput builds the InputFile for a downloaded file, plus a cleanup func
// the caller must always call. Against a local Bot API server the file is
// handed over as a filesystem path, so neither this process nor the HTTP layer
// ever buffers the media - that is what makes multi-GB sends affordable on a
// small VPS. Against the public API it has to be streamed as multipart form
// data, which means holding the file open for the duration of the request.
func (bot *Bot) mediaInput(path string) (gotgbot.InputFileOrString, func(), error) {
	if bot.cfg.BotAPIURL != "" {
		abs, err := filepath.Abs(path)
		if err != nil {
			return nil, nil, err
		}
		// Must be a file:// URI, not a bare path: a bare "/var/lib/..." falls
		// through to the server's URL parser and is rejected with "invalid file
		// HTTP URL specified: URL host is empty". InputFileByID passes the
		// string through as the raw field value.
		return gotgbot.InputFileByID("file://" + filepath.ToSlash(abs)), func() {}, nil
	}
	file, err := os.Open(path)
	if err != nil {
		return nil, nil, err
	}
	return gotgbot.InputFileByReader(fileBase(path), file), func() { file.Close() }, nil
}

func (bot *Bot) sendSingle(j job, f platform.MediaFile) error {
	input, cleanup, err := bot.mediaInput(f.Path)
	if err != nil {
		return err
	}
	defer cleanup()

	caption := bot.captionForFile(j, f)
	switch f.Kind {
	case platform.KindPhoto:
		_, err = j.b.SendPhoto(j.chatID, input, &gotgbot.SendPhotoOpts{Caption: caption})
	case platform.KindAudio:
		_, err = j.b.SendAudio(j.chatID, input, &gotgbot.SendAudioOpts{Caption: caption})
	default:
		_, err = j.b.SendVideo(j.chatID, input, &gotgbot.SendVideoOpts{Caption: caption, SupportsStreaming: true})
	}
	return err
}

func (bot *Bot) sendGroup(j job, files []platform.MediaFile) error {
	const chunkSize = 10
	caption := bot.caption(j)
	for _, f := range files {
		fileCaption := bot.captionForFile(j, f)
		const directLinkMarker = "\n⬇️ Direct download: "
		if marker := strings.Index(fileCaption, directLinkMarker); marker >= 0 {
			caption += fileCaption[marker:]
		}
	}
	for i := 0; i < len(files); i += chunkSize {
		end := min(i+chunkSize, len(files))
		first := i == 0
		if err := retryFlood(func() error { return bot.sendChunk(j, files[i:end], first, caption) }); err != nil {
			return err
		}
	}
	return nil
}

// sendChunk sends one album; it builds fresh inputs each call so a
// flood-control retry doesn't resend already-consumed file readers.
func (bot *Bot) sendChunk(j job, chunk []platform.MediaFile, first bool, caption string) error {
	media := make([]gotgbot.InputMedia, 0, len(chunk))
	cleanups := make([]func(), 0, len(chunk))
	for idx, f := range chunk {
		input, cleanup, err := bot.mediaInput(f.Path)
		if err != nil {
			runAll(cleanups)
			return err
		}
		cleanups = append(cleanups, cleanup)

		// Telegram renders only the first item's caption as the album caption.
		itemCaption := ""
		if first && idx == 0 {
			itemCaption = caption
		}
		if f.Kind == platform.KindPhoto {
			media = append(media, gotgbot.InputMediaPhoto{Media: input, Caption: itemCaption})
		} else {
			media = append(media, gotgbot.InputMediaVideo{Media: input, Caption: itemCaption, SupportsStreaming: true})
		}
	}

	_, err := j.b.SendMediaGroup(j.chatID, media, nil)
	runAll(cleanups)
	return err
}

func runAll(cleanups []func()) {
	for _, c := range cleanups {
		c()
	}
}

func fileBase(path string) string {
	for i := len(path) - 1; i >= 0; i-- {
		if path[i] == '/' || path[i] == '\\' {
			return path[i+1:]
		}
	}
	return path
}
