-- Monthly revenue per category, compared with refunds
WITH paid_orders AS (
    SELECT o.id, o.customer_id, o.region_id, o.created_at, o.discount
    FROM sales.orders o
    WHERE o.status = 'paid' AND o.created_at >= :start_date AND o.created_at < :end_date
      AND NOT EXISTS (SELECT 1 FROM sales.fraud_flags f WHERE f.order_id = o.id AND f.cleared_at IS NULL)
),
category_revenue AS (
    SELECT p.category_id, po.region_id,
           SUM(i.quantity * i.unit_price * (1 - COALESCE(po.discount, 0) / 100)) AS revenue,
           COUNT(DISTINCT po.customer_id) AS buyers,
           SUM(CASE WHEN i.unit_price >= 500 THEN i.quantity ELSE 0 END) AS premium_units
    FROM paid_orders po
    INNER JOIN sales.order_items i ON i.order_id = po.id
    INNER JOIN catalog.products p ON p.id = i.product_id
    WHERE p.is_active = TRUE AND p.sku NOT LIKE 'TEST-%'
    GROUP BY p.category_id, po.region_id
),
refunds AS (
    SELECT p.category_id, SUM(r.amount) AS refunded
    FROM sales.refunds r
    JOIN sales.order_items i ON i.id = r.order_item_id
    JOIN catalog.products p ON p.id = i.product_id
    WHERE r.created_at >= :start_date AND r.reason NOT IN ('duplicate', 'customer''s error')
    GROUP BY p.category_id
)
SELECT c.name AS category, g.name AS region, cr.revenue, cr.buyers, cr.premium_units,
       COALESCE(rf.refunded, 0) AS refunded,
       cr.revenue - COALESCE(rf.refunded, 0) AS net_revenue,
       CASE
           WHEN cr.revenue > 100000 THEN 'high'
           WHEN cr.revenue > 10000 THEN 'medium'
           ELSE 'low'
       END AS tier,
       RANK() OVER (PARTITION BY g.name ORDER BY cr.revenue DESC) AS region_rank
FROM category_revenue cr
JOIN catalog.categories c ON c.id = cr.category_id
JOIN geo.regions g ON g.id = cr.region_id
LEFT OUTER JOIN refunds rf ON rf.category_id = cr.category_id
WHERE cr.revenue > 0
  AND (g.country = 'IN' OR g.country = 'US')
  AND c.id IN (SELECT category_id FROM catalog.category_tags WHERE tag = 'reportable')
ORDER BY net_revenue DESC, category ASC
LIMIT 200;
