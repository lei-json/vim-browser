# Passwords

## Sub-features

The account picker, autofill, OTP, and save and update confirmations use a disposable pass fixture.

## How to get to it (user POV)

Run `:pw`, filter by account and press Return. Use `:pw otp` on a form with a one-time code field. Use `:pw save` or `:pw update` on a filled login form and confirm the account.

## Driving it with test-browser-ui

Check the pass request log, form callbacks and stdin assertions. Run the WebKit security suite for frame visibility, form destinations, field purposes and password constraints.

## Gotchas

The fixture is a CLI stub. Keep real password stores out of these tests. A page setter callback indicates that isolation failed even if autofill appeared to work.
