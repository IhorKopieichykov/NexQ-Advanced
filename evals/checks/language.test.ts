import { checkLanguage } from "./language.ts";

describe("checkLanguage", () => {
  it("knows the three languages", () => {
    expect(checkLanguage("en", "I used a queue.").pass).toBe(true);
    expect(checkLanguage("ru", "Это очередь, которая хранит сообщения.").pass).toBe(true);
    expect(checkLanguage("uk", "Це черга, яка зберігає повідомлення.").pass).toBe(true);
  });

  it("tells Russian from Ukrainian", () => {
    expect(checkLanguage("uk", "Это очередь, которая хранит сообщения, если сервис занят.").pass).toBe(false);
    expect(checkLanguage("ru", "Це черга, яка зберігає повідомлення, якщо сервіс зайнятий.").pass).toBe(false);
  });

  it("finds an answer that changes the language halfway", () => {
    expect(checkLanguage("uk", "Це черга, яка зберігає повідомлення. Если сервис занят, они ждут, и это удобно.").pass).toBe(false);
  });

  it("lets English terms and code be", () => {
    expect(checkLanguage("ru", "Мы взяли RabbitMQ и Redis, а запросы проверяли через EXPLAIN ANALYZE и slow query log.").pass).toBe(true);
    expect(checkLanguage("uk", "Ось код:\n```python\ndef find(numbers, target):\n    return None\n```").pass).toBe(true);
    expect(checkLanguage("ru", "We used RabbitMQ for emails. Да.").pass).toBe(false);
  });

  it("finds Cyrillic letters in an English answer", () => {
    expect(checkLanguage("en", "I used a queue, потому что it was simple.").pass).toBe(false);
  });
});
