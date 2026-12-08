-- migrate: statement-timeout=30m
-- 기대: R5(머리줄) · R3(concurrently 없는 큰 표 인덱스) · R2(not valid 없는 FK) · R4(set not null)
create index message_example_idx on message (created_at);
alter table message add constraint message_example_fk foreign key (work_id) references work(id);
alter table message alter column lane set not null;
