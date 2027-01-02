# Pickup point booking

An older tool at Tidefern Delivery. Shops use it to book a time slot at a pickup point. I supported it from 2021 to 2023.

## Stack

Python, Django, MySQL and server-rendered pages.

## My role

It was my first project at the company. I fixed bugs, added small features and wrote the first automated tests for it with pytest.

## Double bookings

Two shops could book the same slot at the same moment. I added a unique constraint on the pickup point and the time slot, and a clear message for the second shop.

## Django upgrade

I moved the tool from Django 2.2 to Django 4.2 in small steps. I upgraded one version at a time and ran the tests after each step.
