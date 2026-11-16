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
