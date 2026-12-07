"""Exercise the built editor against an isolated settings API in Chromium."""
from functools import partial
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from threading import Thread
from urllib.parse import urlsplit
from playwright.sync_api import sync_playwright

dist = Path(__file__).resolve().parents[2] / "ui" / "dist"
server = ThreadingHTTPServer(("127.0.0.1", 0), partial(SimpleHTTPRequestHandler, directory=str(dist)))
Thread(target=server.serve_forever, daemon=True).start()
values = {}
channels = [{"info": {"id": key, "title": key, "tips": key != "public"}} for key in ["club48", "jetbuilder", "public"]]


def api(route):
    path = urlsplit(route.request.url).path
    if route.request.method == "PUT":
        assert path == "/api/settings"
        body = route.request.post_data_json
        assert body["name"] in {"channel.tip_matrix", "channel.tip_matrix_enabled"}
        key = (body["name"], body["scope"]["id"])
        if body["name"] == "channel.tip_matrix":
            assert body["compare"]["value"] == values.get(key)
        values[key] = body["value"]
        return route.fulfill(json={"new": body["value"]})
    responses = {
        "/api/venues": ["bsc_dex"],
        "/api/venues/kinds": [{"id": "bsc_dex", "kind": "Dex"}],
        "/api/settings/schema": {"settings": [], "events": []},
        "/api/settings": [{"name": name, "scope": {"kind": "Channel", "id": ch}, "value": value}
                          for (name, ch), value in values.items()],
        "/api/channels/bsc_dex": channels,
    }
    if path in responses:
        return route.fulfill(json=responses[path])
    return route.fulfill(status=404, json={"error": "not configured for this test"})


with sync_playwright() as p:
    browser = p.chromium.launch(channel="chrome", headless=True)
    page = browser.new_page()
    page.route("**/api/**", api)
    page.goto(f"http://127.0.0.1:{server.server_port}/#/tips")
    club = page.locator("section").filter(has=page.get_by_role("heading", name="club48"))
    jet = page.locator("section").filter(has=page.get_by_role("heading", name="jetbuilder"))
    club.get_by_role("checkbox").check()
    edit = club.get_by_role("button", name="Настроить матрицу")
    edit.click()
    page.get_by_label("До, строка 1").fill("10")
    page.get_by_label("Процент, строка 1").fill("1")
    page.get_by_role("button", name="Добавить строку").click()
    assert page.get_by_label("От, строка 2").input_value() == "10"
    page.get_by_label("Процент, строка 2").fill("2")
    page.get_by_role("button", name="Сохранить").click()
    page.get_by_role("dialog").wait_for(state="hidden")
    edit.click()
    page.get_by_role("button", name="Удалить").first.click()
    page.get_by_role("button", name="Отмена").click()
    club.get_by_role("checkbox").uncheck()
    edit.wait_for(state="hidden")
    page.reload()
    club.get_by_role("checkbox").check()
    edit.click()
    assert page.get_by_label("Процент, строка 1").input_value() == "1"
    assert page.get_by_label("Процент, строка 2").input_value() == "2"
    page.get_by_role("button", name="Отмена").click()
    assert not jet.get_by_role("checkbox").is_checked()
    assert not page.get_by_role("heading", name="public").count()
    browser.close()
server.shutdown()
