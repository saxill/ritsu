def main():
    words = ["w" + str((i * 7919) % 50000) for i in range(2000000)]
    counts = {}
    for _ in range(5):
        for word in words:
            counts[word] = counts.get(word, 0) + 1
    print(len(counts), counts["w0"])

main()
