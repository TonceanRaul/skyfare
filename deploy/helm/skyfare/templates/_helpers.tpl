{{- define "skyfare.labels" -}}
app.kubernetes.io/part-of: skyfare
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ .Chart.Name }}-{{ .Chart.Version }}
{{- end }}

{{- define "skyfare.image" -}}
{{- $r := .root.Values.image.registry -}}
{{- if $r }}{{ $r }}/{{ .name }}:{{ .root.Values.image.tag }}{{ else }}skyfare/{{ .name }}:{{ .root.Values.image.tag }}{{ end }}
{{- end }}

{{- define "skyfare.secretName" -}}
{{- default (printf "%s-secrets" .Release.Name) .Values.secrets.existingSecret -}}
{{- end }}

{{/* Password env vars from the CloudNativePG-generated "<cluster>-app" secrets, then URLs built from them.
     Kubernetes expands $(VAR) references to env vars defined earlier in the list. */}}
{{- define "skyfare.dbEnv" -}}
{{- $rel := .Release.Name -}}
- name: CATALOG_PW
  valueFrom: { secretKeyRef: { name: {{ $rel }}-catalog-app, key: password } }
- name: CATALOG_URL
  value: postgres://app:$(CATALOG_PW)@{{ $rel }}-catalog-rw:5432/app
- name: CATALOG_READ_URL
  value: postgres://app:$(CATALOG_PW)@{{ $rel }}-catalog-{{ if gt (int .Values.postgres.catalog.instances) 1 }}ro{{ else }}rw{{ end }}:5432/app
{{- $urls := list }}
{{- range $i := until (int .Values.shards) }}
- name: BOOKING{{ $i }}_PW
  valueFrom: { secretKeyRef: { name: {{ $rel }}-booking-{{ $i }}-app, key: password } }
{{- $urls = append $urls (printf "postgres://app:$(BOOKING%d_PW)@%s-booking-%d-rw:5432/app" $i $rel $i) }}
{{- end }}
- name: BOOKING_SHARD_URLS
  value: {{ join "," $urls | quote }}
- name: SHARD_MAP
  value: {{ .Values.shardMap | quote }}
- name: CORE_PW
  valueFrom: { secretKeyRef: { name: {{ $rel }}-core-app, key: password } }
{{- end }}

{{- define "skyfare.commonEnv" -}}
- name: JWT_SECRET
  valueFrom: { secretKeyRef: { name: {{ include "skyfare.secretName" . }}, key: JWT_SECRET } }
- name: INTERNAL_TOKEN
  valueFrom: { secretKeyRef: { name: {{ include "skyfare.secretName" . }}, key: INTERNAL_TOKEN } }
- name: REDIS_URL
  value: redis://{{ .Release.Name }}-valkey:6379
- name: NATS_URL
  value: nats://{{ .Release.Name }}-nats:4222
- name: PAYMENT_URL
  value: http://{{ .Release.Name }}-payment:8084
- name: IDENTITY_URL
  value: http://{{ .Release.Name }}-identity:8081
- name: SEARCH_URL
  value: http://{{ .Release.Name }}-search:8082
- name: BOOKING_URL
  value: http://{{ .Release.Name }}-booking:8083
- name: RUST_LOG
  value: info,sqlx=warn
{{- end }}
