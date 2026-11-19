package platform

import "testing"

func TestXmfyParsePage(t *testing.T) {
	body := []byte(`const videoId = "179276423240195";
                    const target = "dedi_1";`)
	id, target, err := xmfyParsePage(body)
	if err != nil || id != "179276423240195" || target != "dedi_1" {
		t.Fatalf("got %q %q %v", id, target, err)
	}
	if _, _, err := xmfyParsePage([]byte("<html></html>")); err == nil {
		t.Fatal("expected error on page without player")
	}
}

func TestMixdropFromPage(t *testing.T) {
	page := `<a href="https://mixdrop.ag/f/el0eqv8vbvjn8k" target="_blank">`
	m := mixdropLinkRe.FindStringSubmatch(page)
	if m == nil || m[1] != "mixdrop.ag" || m[2] != "el0eqv8vbvjn8k" {
		t.Fatalf("link: %q", m)
	}
	// Trimmed from a real mxdrop.click embed.
	embed := `eval(function(p,a,c,k,e,d){...}('1.13="//3-2.7.6/12/5.4?11=10";1.9="8";',10,14,'|MDCore|delivery42|a|mp4|el0eqv8vbvjn8k|net|mxcontent|x|y|tok|s|v2|wurl'.split('|'),0,{}))`
	w := mixdropWurlRe.FindStringSubmatch(unpackJS(embed))
	if w == nil || w[1] != "//a-delivery42.mxcontent.net/v2/el0eqv8vbvjn8k.mp4?s=tok" {
		t.Fatalf("wurl: %q in %q", w, unpackJS(embed))
	}
}
