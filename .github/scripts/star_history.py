"""Regenerate docs/assets/stars.svg from current GitHub stargazers, in UTC."""

import json
import os
from collections import Counter
from datetime import datetime, timezone
from pathlib import Path
from urllib.request import HTTPRedirectHandler, Request, build_opener

API = "https://api.github.com/repos/e1ement-chem/Chameleon-Reader"
OUTPUT = Path(__file__).resolve().parents[2] / "docs/assets/stars.svg"
ART = """<defs>
  <linearGradient id="skin" x2=".25" y2="1">
    <stop stop-color="#ffe66f"/><stop offset=".53" stop-color="#dce967"/><stop offset="1" stop-color="#94d97a"/>
  </linearGradient>
  <linearGradient id="wash" x2="0" y2="1">
    <stop stop-color="#83cea1" stop-opacity=".48"/><stop offset="1" stop-color="#83cea1" stop-opacity=".06"/>
  </linearGradient>
  <path id="star" d="M0-17 Q2-18 7-6 L17-5 Q19-4 11 4 L12 15 Q11 17 0 10 Q-11 17-12 15 L-11 4 Q-19-4-17-5 L-7-6 Q-2-18 0-17Z" fill="#ffd05c" stroke="#264f40" stroke-width="2.6"/>
  <path id="spark" d="M0-13 Q1-2 10 0 Q1 2 0 13 Q-2 2-10 0 Q-2-2 0-13Z"/>
</defs>
<g stroke="#244d3e" stroke-linecap="round" stroke-linejoin="round" stroke-width="4">
  <ellipse cx="174" cy="288" rx="137" ry="10" fill="#e8e7ca" stroke="none"/>
  <use xlink:href="#star" transform="translate(83 85) rotate(-16) scale(1.23)"/>
  <use xlink:href="#star" transform="translate(289 62) rotate(11) scale(.84)"/>
  <g fill="#eeba4d" stroke="none">
    <use xlink:href="#spark" transform="translate(45 138) scale(.9)"/>
    <use xlink:href="#spark" transform="translate(317 99) scale(.6)"/>
    <use xlink:href="#spark" transform="translate(335 197) scale(.8)"/>
    <circle cx="55" cy="62" r="3"/><circle cx="322" cy="256" r="3"/>
  </g>
  <!-- Curled tail and the little dorsal scales. -->
  <path fill="#70be79" d="M130 170 Q117 147 111 158 L107 166 Q94 154 90 165 L98 187Z"/>
  <path fill="#8ad375" d="M161 222 Q163 288 90 284 C26 282 14 192 70 179 C112 169 135 223 106 246 C89 258 63 249 63 229 Q64 212 81 213 Q93 214 91 228 C113 205 64 184 54 218 C43 266 118 264 115 213 L108 175Z"/>
  <path d="M41 218 Q47 190 71 187 M78 187 L82 188" stroke="#d4ed83" stroke-width="6" fill="none"/>
  <path fill="#b6e36a" d="M112 170 Q69 229 121 271 L218 273 L246 189Z"/>
  <path fill="#ffeb95" stroke="none" d="M136 263 Q120 235 159 199 L210 221 L184 279Z"/>
  <path d="M108 280 Q91 273 108 260 Q119 252 134 267 Q152 265 151 282 Q143 292 108 280Z M250 280 Q263 252 284 269 Q295 288 256 287Z" fill="#d0ea71"/>
  <path d="M118 282 Q113 276 118 272 M132 285 L130 276 M275 284 L276 277" fill="none" stroke-width="3"/>
  <!-- Face, crest and two independently swivelling eyes. -->
  <path fill="#93d570" d="M118 118 Q97 72 126 85 L136 91 Q127 54 154 68 L164 74 Q175 38 189 73Z"/>
  <path fill="url(#skin)" d="M107 139 Q104 113 125 98 Q148 62 199 69 Q237 70 255 100 Q291 102 292 144 C318 198 265 218 208 216 C132 218 87 192 107 139Z"/>
  <path d="M144 94 Q157 82 184 80 M196 80 L199 81" fill="none" stroke="#fff3a6" stroke-width="7"/>
  <path fill="#acda61" stroke="none" d="M114 175 Q157 200 222 184 Q270 183 292 165 Q292 208 209 212 Q136 215 114 175Z"/>
  <path d="M117 147 C106 99 181 75 202 129 M222 128 Q235 90 272 111" fill="none" stroke="#82ae4a" stroke-width="5"/>
  <circle cx="167" cy="140" r="38" fill="#fffef1"/>
  <circle cx="255" cy="139" r="32" fill="#fffef1"/>
  <g stroke="none">
    <g fill="#183f35"><ellipse cx="180" cy="150" rx="19" ry="22"/><ellipse cx="246" cy="148" rx="16" ry="19"/></g>
    <g fill="#fff"><circle cx="186" cy="143" r="6"/><circle cx="250" cy="142" r="5"/></g>
    <g fill="#ffab71"><ellipse cx="143" cy="181" rx="13" ry="6"/><ellipse cx="274" cy="174" rx="11" ry="5"/></g>
    <g fill="#65b268"><circle cx="117" cy="153" r="5"/><circle cx="122" cy="166" r="3"/><circle cx="104" cy="217" r="4"/></g>
  </g>
  <path fill="none" d="M198 181 Q217 198 237 178 M207 166 L208 167 M221 165 L222 166" stroke-width="3.4"/>
  <!-- Open book with a ribbon and fingertips around the covers. -->
  <path fill="#fff3c8" d="M141 217 L145 199 Q187 191 215 217 Q243 189 288 189 L294 211 L216 241Z"/>
  <path fill="#fffceb" d="M135 219 L138 205 Q180 196 215 221 Q249 194 296 196 L297 207 L214 246Z" stroke-width="2.5"/>
  <path d="M128 210 Q176 207 215 224 Q251 202 302 201 L293 270 Q252 268 221 289 Q190 274 138 276Z" fill="#41876e"/>
  <path d="M215 224 L221 289 Q193 272 138 276 L128 210 Q182 207 215 224Z" fill="#2c6c59"/>
  <path d="M209 226 L215 281 M220 226 L225 280" fill="none" stroke="#9bcab0" stroke-width="2"/>
  <path fill="#ffb356" stroke-width="2.6" d="M166 198 Q175 198 181 200 L184 234 L176 229 L169 235Z"/>
  <use xlink:href="#star" transform="translate(259 240) rotate(-10) scale(.87)"/>
  <path d="M132 228 C105 222 105 258 135 257 Q148 260 149 251 Q158 245 149 240 Q155 230 132 228Z M298 218 C323 215 327 247 301 250 Q287 254 286 244 Q279 238 286 233 Q281 223 298 218Z" fill="#e2ec76"/>
  <path d="M149 240 L138 238 M149 251 L138 248 M286 233 L296 230 M286 244 L296 240" stroke-width="3" fill="none"/>
  <path d="M97 64 L103 54 M110 72 L122 67 M305 135 L318 128 M306 145 L321 146" fill="none" stroke-width="3"/>
</g>"""


def timestamp(value):
    return datetime.fromisoformat(value.replace("Z", "+00:00")).astimezone(timezone.utc)


class NoRedirect(HTTPRedirectHandler):
    def redirect_request(self, *args):
        return None


def fetch():
    client = build_opener(NoRedirect())
    headers = {"User-Agent": "ChameleonReader"}
    token = os.environ.get("GITHUB_TOKEN")
    if token:
        headers["Authorization"] = "Bearer " + token

    def get(path):
        accept = "application/vnd.github.star+json" if path else "application/vnd.github+json"
        request = Request(API + path, headers={**headers, "Accept": accept})
        with client.open(request, timeout=30) as response:
            return json.load(response)

    repo = get("")
    count = repo["stargazers_count"]
    stars = {}
    for page in range(1, (count + 99) // 100 + 1):
        for event in get(f"/stargazers?per_page=100&page={page}"):
            stars[event["user"]["id"]] = timestamp(event["starred_at"])
    if count < 0 or count != len(stars):
        raise ValueError("Star count changed during pagination. Keeping the previous chart.")
    return timestamp(repo["created_at"]), list(stars.values())


def render(created, stars, now):
    if now < created or any(not created <= t <= now for t in stars):
        raise ValueError("Unexpected timeline. Keeping the previous chart.")

    # Daily cumulative counts of current stars. For launch day use a minute grid.
    same_day = created.date() == now.date()

    def bucket(t):
        return t.hour * 60 + t.minute if same_day else t.date().toordinal()

    start, end = bucket(created), bucket(now)
    counts = Counter(map(bucket, stars))
    total = len(stars)
    unit = 10 ** (len(str((total + 2) // 3)) - 1)
    step = next(i * unit for i in (1, 2, 3, 4, 5, 6, 8, 10) if i * unit * 3 >= total)

    def y(n):
        return 262 - n * 54 / step

    def x(t):
        return 730 if start == end else 409 + (t - start) * 642 / (end - start)

    # A step line avoids implying that intermediate counts were observed.
    current = counts[start]
    line = f"M{x(start):g} {y(current):.2f}"
    for t in sorted(counts):
        if t > start:
            current += counts[t]
            line += f" H{x(t):.2f} V{y(current):.2f}"
    line += f" H{x(end):g}"
    grid = []
    for tick in range(4):
        n = tick * step
        label = f"{n / 1000:g}k" if n >= 1000 else str(n)
        grid.append(f'<text x="384" y="{y(n)+6:g}" text-anchor="end">{label}</text>')
        grid.append(f'<path d="M402 {y(n):g}h658" stroke="#cad8c6" stroke-width="1.5" stroke-dasharray="4 7"/>')

    labels = [(409, "start", created.strftime("%Y-%m-%d")), (1051, "end", now.strftime("%Y-%m-%d"))]
    if same_day:
        labels = [(730, "middle", now.strftime("%Y-%m-%d") + " UTC")]
        if end != start:
            labels += [(409, "start", created.strftime("%H:%M")), (1051, "end", now.strftime("%H:%M"))]
    elif end - start >= 4:
        mid = created + (now - created) / 2
        labels.append((x(bucket(mid)), "middle", mid.strftime("%Y-%m-%d")))
    for pos, anchor, label in labels:
        grid.append(f'<text x="{pos:g}" y="304" text-anchor="{anchor}">{label}</text>')

    return f"""<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="1120" height="340" viewBox="0 0 1120 340" role="img" aria-labelledby="title desc">
<title id="title">Chameleon Reader · Star history</title>
<desc id="desc">{total:,} GitHub star{"" if total == 1 else "s"} as of {now.date()} UTC. Cumulative count of current stargazers by starred date.</desc>
<rect width="1120" height="340" rx="24" fill="#fffbed"/>
{ART}
<g font-family="Trebuchet MS, Segoe UI, Arial, sans-serif">
  <g font-size="35" font-weight="700" fill="#214d3f">
    <text x="402" y="63">Star history</text>
    <text x="1024" y="63" text-anchor="end">{total:,}</text>
    <use xlink:href="#star" transform="translate(1050 51) rotate(10)" stroke-linejoin="round"/>
  </g>
  <g fill="#4f7164" font-size="19">{''.join(grid)}</g>
</g>
<path d="{line} V262 H{x(start):g}Z" fill="url(#wash)"/>
<path d="{line}" stroke="#28835e" stroke-width="4" stroke-linecap="round" stroke-linejoin="round" fill="none"/>
<circle cx="{x(end):g}" cy="{y(total):.2f}" r="8" fill="#ffd05c" stroke="#214d3f" stroke-width="3"/>
</svg>
"""


def main():
    created, stars = fetch()
    image = render(created, stars, datetime.now(timezone.utc))
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    temp = OUTPUT.with_suffix(".svg.tmp")
    temp.write_text(image, encoding="utf-8", newline="\n")
    temp.replace(OUTPUT)
    print(f"Updated {OUTPUT.name} with {len(stars)} GitHub stars.")


if __name__ == "__main__":
    main()
