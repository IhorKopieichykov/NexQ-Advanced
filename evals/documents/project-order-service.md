# Order service

A project at Brackwell Goods, 2024 to 2025. Three backend developers worked on it for eight months.

## Problem

Orders were handled inside one old shop application. A slow email server or a slow warehouse made the whole checkout slow. On sale days customers waited and sent the same order twice.

## My role

I designed the database schema and the API, and I wrote most of the code for creating and paying orders. Another developer worked on the connection to the warehouse.

## Stack

Python, FastAPI, SQLAlchemy, PostgreSQL, RabbitMQ and Redis. Everything runs in Docker on two virtual servers. GitHub Actions runs the tests and the deployment.

## Messages

RabbitMQ carries the work that the customer does not have to wait for: confirmation emails, invoices and messages to the warehouse. There is one queue for each kind of work. A message that fails three times goes to a dead letter queue, and we look at it by hand.

We chose RabbitMQ because we needed simple task queues and retries, and the operations team already knew it.

## Database indexes

The order history page was slow because the database read all orders of a customer and then sorted them. I added a composite index on customer id and creation date, and a partial index for orders that are not paid yet. The page went from 1.8 seconds to 240 milliseconds.

I found the slow queries with EXPLAIN ANALYZE and the slow query log.

## Repeated orders

The shop sends an idempotency key with every new order. The service keeps the key in PostgreSQL with a unique constraint. If the same key comes again, it returns the first order and does not create a new one.

## Redis

Redis keeps the shopping cart and the product prices for ten minutes. When a price changes, the service deletes the key.

## What I would do differently

I would add tracing from the first day. It was hard to follow one order through several queues.
