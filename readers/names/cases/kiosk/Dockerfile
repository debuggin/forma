FROM scratch AS build
WORKDIR /kiosk
COPY host/ ./host/
COPY scripts/*.lua ./scripts/
RUN sh ./host/pack.sh
