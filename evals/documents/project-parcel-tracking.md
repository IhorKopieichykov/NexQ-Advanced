# Parcel tracking

A project at Tidefern Delivery, 2022 to 2024. I was one of two Python developers.

## Problem

Customers called support to ask where their parcel was. Every carrier reported its updates in its own format, and nobody saw them in one place.

## My role

I wrote the part that receives updates from carriers and turns them into one common format. I also wrote the notifications.

## Stack

Python, Django REST Framework, Celery with RabbitMQ, and PostgreSQL.

## Carrier updates

Three carriers send webhooks. Two carriers have only an API, so a Celery job asks them every ten minutes. Each carrier has its own adapter class, so a new carrier does not change the rest of the code.

Updates can come twice or in the wrong order. The service stores the time the carrier gave to each update and never replaces a newer status with an older one.

## Database

The table with updates grew quickly, so we split it into monthly partitions. Old partitions are moved to cheap storage after one year.

## Difficulties

One carrier changed its format without telling us, and updates from it stopped for a day. After that I added a check of every incoming message and an alert in Grafana when a carrier is silent for an hour.
