# Hélix lab policy: the innate layer. Deterministic, readable, never learned.
# Check it with: helix policy check lab/policy.hx

# Credentials are not for services to read.
no process can read /etc/shadow
no process can read /etc/gshadow

# Nobody plants keys or scheduled jobs from a web service.
no process can write /root/.ssh/**
no process can write /etc/cron*/**
no process can write /var/spool/cron/**

# Outgoing mail is not this service's job (whitepaper example).
no process can connect to port 25
