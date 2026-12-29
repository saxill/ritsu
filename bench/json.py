import json
from dataclasses import dataclass, asdict
@dataclass
class City:
    name: str
    temp: float
    tags: list
def main():
    cities = [City("city " + str(i), i / 7, ["hot", "dry"]) for i in range(300000)]
    total = 0
    for _ in range(3):
        text = json.dumps([c.__dict__ for c in cities], ensure_ascii=False)
        back = [City(**d) for d in json.loads(text)]
        total += len(text) + len(back)
    print(total > 0, back == cities)
main()
