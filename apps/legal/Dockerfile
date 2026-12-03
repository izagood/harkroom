# harkroom.com 처리방침·약관·지원 쪽 이미지. 빌드 컨텍스트는 이 폴더(apps/legal)다.
#   docker build -t harkroom-legal apps/legal && docker run --rm -p 8080:8080 harkroom-legal
FROM node:22-alpine AS build
WORKDIR /legal
COPY build.mjs ./
COPY src ./src
RUN node build.mjs

# 비루트(uid 101)·8080 으로 도는 nginx. 쿠버네티스에서 runAsNonRoot·readOnlyRootFilesystem(+ /tmp emptyDir)을 걸어도 된다.
FROM nginxinc/nginx-unprivileged:1.29-alpine
COPY nginx.conf /etc/nginx/conf.d/default.conf
COPY --from=build /legal/dist /usr/share/nginx/html
EXPOSE 8080
