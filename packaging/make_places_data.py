"""Writes the built-in place data from Wikidata (a one-off, dev-time fetch).

Produces crates/core/data/countries.json (countries with their labels (names, en) and
aliases in every language and a coordinate) and crates/core/data/town_types.json (the QIDs of
settlement and municipality types). Standard library only. Run from the
repository root:
    python -I packaging/make_places_data.py
"""
import json
import os
import re
import time
import urllib.parse
import urllib.request

ENDPOINT = "https://query.wikidata.org/sparql"
USER_AGENT = "Juttusihti/dev-data (https://github.com/tero-k/juttusihti)"
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "crates", "core", "data")

# Human settlement and municipality; their subclasses count as town types too.
TOWN_ROOTS = ("Q486972", "Q15284")

COUNTRY_FILTER = """
  ?item wdt:P297 ?code .
  ?item wdt:P625 ?coord .
  FILTER NOT EXISTS { ?item wdt:P576 ?dissolved . }
"""


def sparql(query):
    data = urllib.parse.urlencode({"query": query, "format": "json"}).encode()
    req = urllib.request.Request(
        ENDPOINT, data=data,
        headers={"User-Agent": USER_AGENT, "Accept": "application/sparql-results+json"},
    )
    for attempt in range(4):
        try:
            with urllib.request.urlopen(req, timeout=120) as resp:
                return json.load(resp)["results"]["bindings"]
        except Exception as err:  # retry transient failures
            if attempt == 3:
                raise
            print("retrying after", err)
            time.sleep(5 * (attempt + 1))


def qid(uri):
    return uri.rsplit("/", 1)[1]


def countries():
    rows = sparql("""
SELECT ?item ?code ?coord ?links WHERE {%s ?item wikibase:sitelinks ?links . }""" % COUNTRY_FILTER)
    # One code can still match several items; keep the one with most sitelinks.
    best = {}
    for r in rows:
        code = r["code"]["value"]
        links = int(r["links"]["value"])
        m = re.match(r"Point\(([-\d.eE+]+) ([-\d.eE+]+)\)", r["coord"]["value"])
        if not m:
            continue
        entry = (links, qid(r["item"]["value"]), float(m.group(2)), float(m.group(1)))
        if code not in best or (entry[0], entry[1]) > (best[code][0], best[code][1]):
            if code in best and best[code][1] != entry[1]:
                print("duplicate code", code, "keeping", entry[1], "over", best[code][1])
            best[code] = entry
    chosen = {v[1]: code for code, v in best.items()}
    names = {q: set() for q in chosen}
    aliases = {q: set() for q in chosen}
    for prop, target in (("rdfs:label", names), ("skos:altLabel", aliases)):
        rows = sparql("SELECT ?item ?name WHERE {%s ?item %s ?name . }" % (COUNTRY_FILTER, prop))
        for r in rows:
            q = qid(r["item"]["value"])
            if q in target:
                target[q].add(r["name"]["value"])
    english = {}
    for r in sparql('SELECT ?item ?name WHERE {%s ?item rdfs:label ?name . FILTER(LANG(?name) = "en") }' % COUNTRY_FILTER):
        english[qid(r["item"]["value"])] = r["name"]["value"]
    out = []
    for code in sorted(best):
        _, q, lat, lon = best[code]
        out.append({"code": code, "qid": q, "lat": round(lat, 4), "lon": round(lon, 4),
                    "en": english.get(q, code),
                    "names": sorted(names[q]), "aliases": sorted(aliases[q] - names[q])})
    return out


def town_types():
    found = set()
    for root in TOWN_ROOTS:
        rows = sparql("SELECT ?t WHERE { ?t wdt:P279* wd:%s . }" % root)
        found.update(qid(r["t"]["value"]) for r in rows)
    return sorted(found, key=lambda q: int(q[1:]))


def write_lines(path, items):
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write("[\n")
        f.write(",\n".join(json.dumps(i, ensure_ascii=False, sort_keys=True) for i in items))
        f.write("\n]\n")


def main():
    os.makedirs(OUT, exist_ok=True)
    c = countries()
    write_lines(os.path.join(OUT, "countries.json"), c)
    print(len(c), "countries")
    t = town_types()
    write_lines(os.path.join(OUT, "town_types.json"), t)
    print(len(t), "town types")


if __name__ == "__main__":
    main()
